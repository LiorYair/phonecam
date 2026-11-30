export type PreviewPacket =
  | { kind: "config"; codec: number; width: number; height: number }
  | { kind: "frame"; key: boolean; timestamp: number; rotation: number; data: Uint8Array };

/** Parse the small binary envelope sent over the preview Tauri channel. */
export function parsePreviewPacket(buffer: ArrayBuffer): PreviewPacket | null {
  if (buffer.byteLength < 1) return null;
  const bytes = new Uint8Array(buffer);
  const view = new DataView(buffer);
  if (bytes[0] === 0x10) {
    if (bytes.length < 6 || (bytes[1] !== 1 && bytes[1] !== 2)) return null;
    const width = view.getUint16(2, true);
    const height = view.getUint16(4, true);
    if (!width || !height) return null;
    return { kind: "config", codec: bytes[1], width, height };
  }
  if (bytes[0] !== 0x11 || bytes.length <= 12 || (bytes[1] !== 0 && bytes[1] !== 1)) return null;
  const timestamp = Number(view.getBigInt64(2, true));
  const rotation = view.getUint16(10, true);
  if (!Number.isSafeInteger(timestamp) || ![0, 90, 180, 270].includes(rotation)) return null;
  return { kind: "frame", key: bytes[1] === 1, timestamp, rotation, data: bytes.subarray(12) };
}

/** Retained event snapshots supersede any older notifications received meanwhile. */
export function createEventSequenceGate() {
  let last = 0;
  return {
    accept(event: Record<string, unknown>): boolean {
      const sequence = event._sequence;
      if (typeof sequence !== "number" || !Number.isSafeInteger(sequence)) return true;
      if (sequence <= last) return false;
      last = sequence;
      return true;
    },
  };
}

/** Buffer live events until a retained startup snapshot has been applied. */
export function createStartupEventReplay(handle: (event: Record<string, unknown>) => void) {
  const gate = createEventSequenceGate();
  const buffered: Record<string, unknown>[] = [];
  let waitingForSnapshot = true;
  const apply = (event: Record<string, unknown>) => {
    if (gate.accept(event)) handle(event);
  };
  return {
    receive(event: Record<string, unknown>) {
      if (waitingForSnapshot) buffered.push(event);
      else apply(event);
    },
    replay(snapshot: Record<string, unknown>[]) {
      if (!waitingForSnapshot) return;
      for (const event of snapshot) apply(event);
      waitingForSnapshot = false;
      for (const event of buffered) apply(event);
      buffered.length = 0;
    },
  };
}
