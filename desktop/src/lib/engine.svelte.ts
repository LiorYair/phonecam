import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createStartupEventReplay } from "./previewProtocol";

export type Mode = { width: number; height: number; fps: number; highSpeed: boolean };

export type Lens = {
  id: string;
  name: string;
  front: boolean;
  focalMm: number;
  manualSensor: boolean;
  iso: [number, number] | null;
  exposureNs: [number, number] | null;
  ev: [number, number];
  evStep: number;
  minFocusDiopters: number;
  awbModes: number[];
  ois: boolean;
  eis: boolean;
  maxZoom: number;
  modes: Mode[];
};

export type Settings = {
  lensId: string;
  width: number;
  height: number;
  fps: number;
  codec: "H264" | "HEVC";
  bitrate: number;
  manualExposure: boolean;
  iso: number;
  shutterNs: number;
  ev: number;
  aeLock: boolean;
  awbMode: number;
  awbLock: boolean;
  manualFocus: boolean;
  focusDiopters: number;
  zoom: number;
  ois: boolean;
  eis: boolean;
  torch: boolean;
  orientation: "AUTO" | "LANDSCAPE" | "PORTRAIT";
};

export type Live = { iso: number; exposureNs: number; focusDiopters: number; cameraFps: number };

export type Phase = "starting" | "searching" | "connecting" | "pairing" | "live" | "error";

export type Stats = { fps: number; decodeMs: number; mbps: number; width: number; height: number };

/**
 * Everything the window shows, fed by the Rust engine's events. Settings the
 * user is dragging are applied locally at once and protected from being
 * overwritten by the phone's periodic state for a moment, so sliders never
 * jump back under the cursor.
 */
class EngineStore {
  phase = $state<Phase>("starting");
  status = $state("Starting…");
  error = $state<string | null>(null);
  pairingCode = $state<string | null>(null);
  pairingMismatch = $state(false);
  address = $state<string | null>(null);
  device = $state<string | null>(null);
  android = $state<string | null>(null);
  lenses = $state<Lens[]>([]);
  settings = $state<Settings | null>(null);
  live = $state<Live | null>(null);
  stats = $state<Stats | null>(null);
  phoneFps = $state(0);
  dropped = $state(0);
  encoder = $state("");
  decoder = $state("");
  camera = $state<{ ok: boolean; text?: string; path?: string; system?: boolean } | null>(null);
  codecs = $state<{ h264: boolean; hevc: boolean }>({ h264: true, hevc: false });
  pcName = $state("");
  testPattern = $state(false);
  /** Android thermal status: 0 cool … 3 severe … 6 shutdown. */
  thermal = $state(0);
  throttled = $state(false);
  phoneError = $state<string | null>(null);
  controlError = $state<string | null>(null);
  transport = $state<"usb" | "wifi" | "local" | null>(null);
  usb = $state<{
    state: "missing" | "searching" | "unauthorized" | "offline" | "ready" | "error";
    message?: string;
    address?: string;
  }>({ state: "missing" });
  /** Where phones can dial this PC (`address` is null when the PC has no network). */
  listening = $state<{ address: string | null; port: number; error?: string } | null>(null);
  /** A new phone that dialled in and waits to be allowed. */
  approval = $state<{ name: string; code: string; address: string } | null>(null);
  /** RivaTuner (MSI Afterburner's overlay) is running; its hook crashes the preview. */
  rtss = $state(false);

  private heldUntil = new Map<string, number>();
  private pending: Partial<Settings> = {};
  private flushTimer: ReturnType<typeof setTimeout> | null = null;
  private startPromise: Promise<void> | null = null;

  lens = $derived(this.lenses.find((l) => l.id === this.settings?.lensId) ?? null);
  mode = $derived(
    this.lens?.modes.find((m) => m.width === this.settings?.width && m.height === this.settings?.height && m.fps === this.settings?.fps) ??
      null,
  );

  async start() {
    if (this.startPromise) return this.startPromise;
    this.startPromise = (async () => {
      const replay = createStartupEventReplay((event) => this.handle(event));
      try {
        await listen<Record<string, unknown>>("engine", (e) => {
          replay.receive(e.payload);
        });
        const history = await invoke<Record<string, unknown>[]>("ready");
        replay.replay(history);
      } catch (e) {
        replay.replay([]);
        this.phase = "error";
        this.error = `Could not initialize PhoneCam: ${String(e)}`;
      }
    })();
    return this.startPromise;
  }

  /** Changes camera settings on the phone. Rapid calls (slider drags) are coalesced. */
  set(change: Partial<Settings>) {
    if (!this.settings) return;
    const now = performance.now();
    for (const key of Object.keys(change)) this.heldUntil.set(key, now + 1200);
    this.settings = { ...this.settings, ...change };
    this.controlError = null;
    Object.assign(this.pending, change);
    if (this.flushTimer) return;
    this.flushTimer = setTimeout(() => {
      this.flushTimer = null;
      const set = this.pending;
      this.pending = {};
      void invoke<boolean | void>("control", { set }).then((ok) => {
        if (ok === false) this.controlError = "Could not send the camera setting change. Reconnect and try again.";
      }).catch((e) => {
        this.controlError = `Could not change camera settings: ${String(e)}`;
      });
    }, 40);
  }

  connect(address: string | null) {
    return this.invokeAction("connect", { address });
  }

  async registerSystem() {
    const ok = await invoke<boolean>("register_camera_system");
    if (this.camera) this.camera = { ...this.camera, system: ok };
    return ok;
  }

  /** Turns RivaTuner's overlay off for WebView2; hides the warning once it worked. */
  async excludeRtss() {
    await invoke("exclude_rtss");
    this.rtss = false;
  }

  /** Drops the current connection and connects again, to the same pinned address if any. */
  reconnect() {
    return this.invokeAction("reconnect").catch(() => false);
  }

  approve(ok: boolean) {
    this.approval = null;
    return invoke("approve_phone", { ok });
  }

  allowFirewall() {
    return invoke("allow_firewall");
  }

  toggleTestPattern() {
    this.testPattern = !this.testPattern;
    void invoke<boolean | void>("test_pattern", { on: this.testPattern }).then((ok) => {
      if (ok === false) this.controlError = "The test pattern change was not accepted.";
    }).catch((e) => {
      this.controlError = `Could not change the test pattern: ${String(e)}`;
    });
  }

  private async invokeAction(command: string, args?: Record<string, unknown>) {
    this.controlError = null;
    try {
      const result = await invoke<boolean | void>(command, args);
      if (result === false) {
        const action = command === "reconnect" ? "reconnect" : "connect";
        this.controlError = `PhoneCam could not ${action}.`;
        throw new Error(this.controlError);
      }
      return result;
    } catch (e) {
      if (!this.controlError) {
        const action = command === "reconnect" ? "reconnect" : "connect";
        this.controlError = `PhoneCam could not ${action}: ${String(e)}`;
      }
      throw e;
    }
  }

  private clearConnection() {
    if (this.flushTimer) clearTimeout(this.flushTimer);
    this.flushTimer = null;
    this.pending = {};
    this.heldUntil.clear();
    this.settings = null;
    this.lenses = [];
    this.live = null;
    this.stats = null;
    this.phoneFps = 0;
    this.dropped = 0;
    this.encoder = "";
    this.decoder = "";
    this.thermal = 0;
    this.throttled = false;
    this.phoneError = null;
    this.device = null;
    this.android = null;
    this.pairingCode = null;
    this.pairingMismatch = false;
    this.approval = null;
    this.address = null;
    this.transport = null;
    this.controlError = null;
  }

  private handle(e: Record<string, any>) {
    switch (e.event) {
      case "searching":
        if (this.phase !== "live") this.phase = "searching";
        break;
      case "connecting":
        this.address = e.address;
        if (this.phase !== "pairing") this.phase = "connecting";
        break;
      case "pairing":
        this.phase = "pairing";
        this.pairingCode = e.code;
        this.pairingMismatch = e.mismatch;
        break;
      case "rtss":
        this.rtss = true;
        break;
      case "approve":
        this.approval = { name: e.name, code: e.code, address: e.address };
        break;
      case "listening":
        this.listening = { address: e.address, port: e.port, error: e.error };
        break;
      case "usb":
        if (["missing", "searching", "unauthorized", "offline", "ready", "error"].includes(e.state)) {
          this.usb = { state: e.state, message: e.message, address: e.address };
        }
        break;
      case "connected":
        this.phase = "live";
        this.error = null;
        this.controlError = null;
        this.pairingCode = null;
        this.approval = null;
        this.address = e.address;
        this.transport = ["usb", "wifi", "local"].includes(e.transport) ? e.transport : null;
        break;
      case "disconnected":
        this.clearConnection();
        this.phase = "searching";
        this.error = e.reason && !String(e.reason).startsWith("Phone not found") ? e.reason : null;
        break;
      case "hello":
        this.device = e.data.device;
        this.android = e.data.android;
        this.lenses = e.data.lenses;
        this.applyState(e.data.state);
        break;
      case "state":
        this.applyState(e.data);
        break;
      case "stats":
        this.stats = { fps: e.fps, decodeMs: e.decodeMs, mbps: e.mbps, width: e.width, height: e.height };
        break;
      case "decoder":
        this.decoder = e.name;
        break;
      case "status":
        this.status = e.text;
        break;
      case "camera":
        this.camera = { ok: e.ok, text: e.text, path: e.path, system: e.system };
        break;
      case "codecs":
        this.codecs = { h264: e.h264, hevc: e.hevc };
        break;
      case "identity":
        this.pcName = e.name;
        break;
      case "fatal":
        this.phase = "error";
        this.error = e.text;
        break;
    }
  }

  private applyState(s: any) {
    if (!s) return;
    const now = performance.now();
    const incoming = s.settings as Settings;
    if (incoming) {
      const merged = { ...incoming } as Record<string, unknown>;
      if (this.settings) {
        for (const [key, until] of this.heldUntil) {
          if (until > now) merged[key] = (this.settings as Record<string, unknown>)[key];
        }
      }
      this.settings = merged as Settings;
    }
    if (s.live) this.live = s.live;
    this.phoneFps = s.sentFps ?? 0;
    this.dropped = s.dropped ?? 0;
    this.encoder = s.encoder ?? "";
    this.thermal = s.thermal ?? 0;
    this.throttled = s.throttled ?? false;
    this.phoneError = s.error ?? null;
  }
}

export const engine = new EngineStore();
