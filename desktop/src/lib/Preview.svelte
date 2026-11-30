<script lang="ts">
  import { invoke, Channel } from "@tauri-apps/api/core";
  import { onMount } from "svelte";
  import { parsePreviewPacket } from "./previewProtocol";

  let { active }: { active: boolean } = $props();

  let canvas: HTMLCanvasElement;
  let box: HTMLDivElement;
  let hasPicture = $state(false);
  let previewError = $state<string | null>(null);

  /**
   * Live preview decoded by WebCodecs on the GPU, from the same encoded
   * stream the virtual camera gets. Nothing is re-encoded for it.
   */
  onMount(() => {
    const ctx = canvas.getContext("2d", { alpha: false, desynchronized: true });
    let decoder: VideoDecoder | null = null;
    let codec = 1;
    // Stream size from the config packet. HEVC decoders in WebView2 need it:
    // configured without it after a resolution change, one kept producing
    // 1280x720 frames from a 2560x1440 stream (a zoomed-in corner).
    let size = { width: 0, height: 0 };
    let waitingForKey = true;
    let rotation = 0;
    let latest: VideoFrame | null = null;
    let raf = 0;
    let running = false;

    const log = (line: string) => void invoke("js_log", { line: `${new Date().toISOString()} ${line}` }).catch(() => {});
    let outputs = 0;
    const clearLatest = () => {
      latest?.close();
      latest = null;
    };
    const reset = (preserveError = false) => {
      const previous = decoder;
      decoder = null;
      try {
        previous?.close();
      } catch {}
      clearLatest();
      waitingForKey = true;
      hasPicture = false;
      if (!preserveError) previewError = null;
      if (ctx) {
        ctx.fillStyle = "#000";
        ctx.fillRect(0, 0, canvas.width, canvas.height);
      }
    };

    const draw = () => {
      raf = requestAnimationFrame(draw);
      const frame = latest;
      if (!frame) return;
      latest = null;
      if (!ctx || !frame.displayWidth || !frame.displayHeight) {
        frame.close();
        return;
      }
      const dpr = window.devicePixelRatio || 1;
      const cw = Math.round(box.clientWidth * dpr);
      const ch = Math.round(box.clientHeight * dpr);
      if (canvas.width !== cw || canvas.height !== ch) {
        canvas.width = cw;
        canvas.height = ch;
      }
      const turned = rotation % 180 !== 0;
      const fw = turned ? frame.displayHeight : frame.displayWidth;
      const fh = turned ? frame.displayWidth : frame.displayHeight;
      const scale = Math.min(cw / fw, ch / fh);
      ctx.fillStyle = "#000";
      ctx.fillRect(0, 0, cw, ch);
      ctx.save();
      ctx.translate(cw / 2, ch / 2);
      ctx.rotate((rotation * Math.PI) / 180);
      const w = frame.displayWidth * scale;
      const h = frame.displayHeight * scale;
      ctx.drawImage(frame, -w / 2, -h / 2, w, h);
      ctx.restore();
      frame.close();
      if (!hasPicture) hasPicture = true;
    };
    raf = requestAnimationFrame(draw);

    const codecString = (data: Uint8Array): string => {
      if (codec === 2) return "hev1.1.6.L153.B0";
      for (let i = 0; i + 6 < data.length; i++) {
        if (data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1 && (data[i + 3] & 0x1f) === 7) {
          const hex = (b: number) => b.toString(16).padStart(2, "0");
          return `avc1.${hex(data[i + 4])}${hex(data[i + 5])}${hex(data[i + 6])}`;
        }
      }
      return "avc1.640028";
    };

    const configure = (data: Uint8Array) => {
      if (typeof VideoDecoder === "undefined") {
        previewError = "This PC does not support video preview. The virtual camera still works.";
        return false;
      }
      const config: VideoDecoderConfig = { codec: codecString(data), optimizeForLatency: true, hardwareAcceleration: "prefer-hardware" };
      if (size.width && size.height) {
        config.codedWidth = size.width;
        config.codedHeight = size.height;
      }
      let instance: VideoDecoder;
      try {
        instance = new VideoDecoder({
          output: (frame) => {
            if (decoder !== instance) {
              frame.close();
              return;
            }
            if (outputs++ % 300 === 0) log(`output #${outputs} ${frame.displayWidth}x${frame.displayHeight}`);
            clearLatest();
            latest = frame;
          },
          error: (e) => {
            if (decoder !== instance) return;
            log(`decoder error: ${e.message}`);
            previewError = codec === 2
              ? "HEVC preview is not available on this PC. The virtual camera still works."
              : `Video preview failed: ${e.message}`;
            reset(true);
          },
        });
        decoder = instance;
        log(`configure ${config.codec} ${config.codedWidth ?? "?"}x${config.codedHeight ?? "?"}`);
        instance.configure(config);
        waitingForKey = false;
        previewError = null;
        return true;
      } catch (err) {
        previewError = codec === 2 ? "HEVC preview is not available on this PC. The virtual camera still works." : `Video preview failed: ${String(err)}`;
        reset(true);
        return false;
      }
    };

    const onPacket = (buffer: ArrayBuffer) => {
      const packet = parsePreviewPacket(buffer);
      if (!packet) return;
      if (packet.kind === "config") {
        codec = packet.codec;
        size = { width: packet.width, height: packet.height };
        log(`config packet codec=${codec} ${size.width}x${size.height}`);
        reset();
        return;
      }
      const { key, timestamp: pts, rotation: packetRotation, data } = packet;
      rotation = packetRotation;
      if (waitingForKey) {
        if (!key) return;
        if (!configure(data)) return;
      }
      // Never queue up: a busy decoder skips ahead to the next key frame.
      if (!decoder) return;
      if (decoder.decodeQueueSize > 3) {
        reset();
        if (!key || !configure(data)) return;
      }
      try {
        decoder?.decode(new EncodedVideoChunk({ type: key ? "key" : "delta", timestamp: pts, data }));
      } catch (err) {
        log(`decode threw: ${err}`);
        previewError = `Video preview failed: ${String(err)}`;
        reset(true);
      }
    };

    const sync = () => {
      const want = active && document.visibilityState === "visible";
      if (want && !running) {
        running = true;
        reset();
        if (!ctx) previewError = "Video preview could not initialize on this PC. The virtual camera still works.";
        // A fresh channel every time: Tauri unregisters a channel's handler once
        // the Rust side drops it, so a reused one would silently receive nothing.
        const channel = new Channel<ArrayBuffer>();
        channel.onmessage = onPacket;
        log("preview start");
        void invoke("start_preview", { channel }).catch((err) => {
          if (!running) return;
          running = false;
          previewError = `Could not start video preview: ${String(err)}`;
          reset(true);
        });
      } else if (!want && running) {
        running = false;
        void invoke("stop_preview").catch(() => {});
        reset();
      }
    };
    const onVisibility = () => sync();
    document.addEventListener("visibilitychange", onVisibility);
    const stopEffect = $effect.root(() => {
      $effect(() => {
        active;
        sync();
        if (!active) reset();
      });
    });

    return () => {
      stopEffect();
      document.removeEventListener("visibilitychange", onVisibility);
      cancelAnimationFrame(raf);
      void invoke("stop_preview").catch(() => {});
      reset();
      latest?.close();
    };
  });
</script>

<div class="preview" bind:this={box}>
  <canvas bind:this={canvas} class:visible={hasPicture}></canvas>
  {#if previewError}
    <p class="note">{previewError}</p>
  {/if}
</div>

<style>
  .preview {
    position: absolute;
    inset: 0;
  }
  canvas {
    width: 100%;
    height: 100%;
    display: block;
    opacity: 0;
    transition: opacity 0.4s ease;
  }
  canvas.visible {
    opacity: 1;
  }
  .note {
    position: absolute;
    left: 50%;
    bottom: 24px;
    transform: translateX(-50%);
    color: var(--dim);
    font-size: 13px;
  }
</style>
