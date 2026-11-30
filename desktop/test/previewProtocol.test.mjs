import { test } from "node:test";
import assert from "node:assert/strict";
import { createEventSequenceGate, createStartupEventReplay, parsePreviewPacket } from "../src/lib/previewProtocol.ts";

test("preview packet parser validates envelopes and parses config and frames", () => {
  assert.equal(parsePreviewPacket(new ArrayBuffer(0)), null);
  assert.equal(parsePreviewPacket(new Uint8Array([0x10, 1, 0]).buffer), null);
  assert.equal(parsePreviewPacket(new Uint8Array([0x10, 3, 1, 0, 1, 0]).buffer), null);

  const config = new Uint8Array([0x10, 2, 0x80, 0x07, 0x38, 0x04]).buffer;
  assert.deepEqual(parsePreviewPacket(config), { kind: "config", codec: 2, width: 1920, height: 1080 });

  const raw = new ArrayBuffer(14);
  const bytes = new Uint8Array(raw);
  const view = new DataView(raw);
  bytes[0] = 0x11;
  bytes[1] = 1;
  view.setBigInt64(2, 1234n, true);
  view.setUint16(10, 90, true);
  bytes[12] = 0xaa;
  bytes[13] = 0xbb;
  assert.deepEqual(parsePreviewPacket(raw), {
    kind: "frame", key: true, timestamp: 1234, rotation: 90, data: new Uint8Array([0xaa, 0xbb]),
  });
  bytes[1] = 2;
  assert.equal(parsePreviewPacket(raw), null);
  bytes[1] = 0;
  view.setUint16(10, 45, true);
  assert.equal(parsePreviewPacket(raw), null);
});

test("sequence gate ignores retained-history duplicates but accepts legacy events", () => {
  const gate = createEventSequenceGate();
  assert.equal(gate.accept({ _sequence: 8 }), true);
  assert.equal(gate.accept({ _sequence: 7 }), false);
  assert.equal(gate.accept({ _sequence: 8 }), false);
  assert.equal(gate.accept({ _sequence: 9 }), true);
  assert.equal(gate.accept({ event: "legacy" }), true);
});

test("startup replay applies snapshot before raced events and drops snapshot duplicates", () => {
  const applied = [];
  const replay = createStartupEventReplay((event) => applied.push(event.event));
  replay.receive({ event: "stale live callback", _sequence: 4 });
  replay.receive({ event: "after snapshot", _sequence: 7 });
  replay.replay([
    { event: "retained state", _sequence: 5 },
    { event: "latest state", _sequence: 6 },
  ]);
  replay.receive({ event: "late duplicate", _sequence: 6 });
  replay.receive({ event: "legacy event" });
  assert.deepEqual(applied, ["retained state", "latest state", "after snapshot", "legacy event"]);
});
