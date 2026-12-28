import { readFile, writeFile } from "node:fs/promises";

// Keep the picker and demo firmware usable even if WebAssembly is disabled.
const wasm = await readFile("../target/wasm32-unknown-unknown/release/wren_ui_sim.wasm");
const { instance } = await WebAssembly.instantiate(wasm);
const sim = instance.exports;
const names = Array.from({ length: sim.screen_count() }, (_, i) => {
  const bytes = new Uint8Array(sim.memory.buffer, sim.screen_name(i), sim.screen_name_len(i));
  return new TextDecoder().decode(bytes);
});
await writeFile("src/screens.json", JSON.stringify(names));
await writeFile("src/wren.wasm", wasm);
