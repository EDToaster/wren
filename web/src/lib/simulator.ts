import { validName, type DisplaySettings } from "../protocol";
import screens from "../screens.json";
import wasmUrl from "../wren.wasm?url";

// tools/wren-ui-sim/src/lib.rs. The Rust side owns all gesture recognition,
// keyboard state, rendering and deadlines. Only the simulated keystrokes loop.
interface Panel {
  memory: WebAssembly.Memory;
  reset(screen: number, preset: number): void;
  names(): number;
  set_model(layers: number, brightness: number, minutes: number): void;
  set_keys(keys: bigint): void;
  touch(x: number, y: number): void;
  key(key: number): void;
  advance(ms: number): number;
  take_command(): number;
  backlight(): number;
  pixels(): number;
}

export const WIDTH = 280;
export const HEIGHT = 240;
export const PRESETS = ["At rest", "Half lost", "Low battery", "Typing", "Pairing"];
const keys = ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Enter", "0", "1", "2", "3", "4"];

function paint(panel: Panel, canvas: HTMLCanvasElement) {
  // The first pixels() can grow WASM memory, so get the pointer first.
  const at = panel.pixels();
  const data = new Uint8ClampedArray(panel.memory.buffer, at, WIDTH * HEIGHT * 4);
  canvas.getContext("2d")!.putImageData(new ImageData(data, WIDTH, HEIGHT), 0, 0);
}

export async function loadSimulator() {
  const response = await fetch(wasmUrl);
  if (!response.ok) throw new Error(response.statusText);
  const { instance } = await WebAssembly.instantiate(await response.arrayBuffer());
  const panel = instance.exports as unknown as Panel;
  const canvas = document.createElement("canvas");
  canvas.width = WIDTH;
  canvas.height = HEIGHT;
  const pictures = screens.map((_, i) => {
    panel.reset(i, 0);
    paint(panel, canvas);
    return canvas.toDataURL();
  });
  return { panel, pictures };
}

export function startSimulator(panel: Panel, canvas: HTMLCanvasElement, screen: number, preset: number, choose: (index: number) => void) {
  panel.reset(screen, preset);
  let last = performance.now();
  let timer: number | undefined;
  let pointer: number | undefined;
  let letter = 0;
  let applySettings: (() => void) | undefined;

  function frame(input?: () => void) {
    clearTimeout(timer);
    const now = performance.now();
    panel.advance(Math.round(now - last));
    last = now;
    input?.();
    for (let c = panel.take_command(); c; c = panel.take_command()) {
      // Only a design change edits the draft. Never send simulated taps to hardware.
      if (c >> 8 === 4) choose(c & 255);
    }
    const delay = panel.advance(0);
    paint(panel, canvas);
    canvas.style.filter = `brightness(${panel.backlight()}%)`;
    if (delay >= 0) timer = window.setTimeout(frame, delay);
  }

  const typing = PRESETS[preset] === "Typing" ? window.setInterval(() => {
    frame(() => panel.set_keys(1n << BigInt((letter++ * 7) % 36)));
  }, 135) : undefined;

  function move(e: PointerEvent) {
    if (e.pointerId !== pointer) return;
    const rect = canvas.getBoundingClientRect();
    const x = Math.floor((e.clientX - rect.left) * WIDTH / rect.width);
    const y = Math.floor((e.clientY - rect.top) * HEIGHT / rect.height);
    frame(() => panel.touch(Math.max(0, Math.min(WIDTH - 1, x)), Math.max(0, Math.min(HEIGHT - 1, y))));
  }
  canvas.onpointerdown = (e) => {
    if (pointer !== undefined || e.button !== 0) return;
    pointer = e.pointerId;
    canvas.setPointerCapture(pointer);
    move(e);
  };
  canvas.onpointermove = move;
  canvas.onpointerup = (e) => {
    if (e.pointerId !== pointer) return;
    move(e);
    pointer = undefined;
    frame(() => panel.touch(-1, -1));
  };
  canvas.onlostpointercapture = () => {
    if (pointer === undefined) return;
    pointer = undefined;
    // A touch interrupted by the OS must not register as a tap.
    panel.reset(screen, preset);
    frame(applySettings);
  };
  canvas.onkeydown = (e) => {
    const key = keys.indexOf(e.key);
    if (key < 0) return;
    e.preventDefault();
    frame(() => panel.key(key));
  };
  return {
    configure(settings: DisplaySettings, layers: number) {
      const at = panel.names();
      const bytes = new Uint8Array(panel.memory.buffer, at, 5 * 10 + 8 * 6);
      bytes.fill(0);
      let offset = 0;
      function put(name: string, limit: number) {
        if (validName(name, limit)) bytes.set(new TextEncoder().encode(name), offset);
        offset += limit;
      }
      settings.host_names.forEach((n) => put(n, 10));
      settings.layer_names.forEach((n) => put(n, 6));
      applySettings = () => panel.set_model(layers, settings.brightness_pct, settings.off_after_min);
      frame(applySettings);
    },
    stop() {
      clearTimeout(timer);
      clearInterval(typing);
      canvas.onpointerdown = canvas.onpointermove = canvas.onpointerup = canvas.onlostpointercapture = canvas.onkeydown = null;
    },
  };
}
