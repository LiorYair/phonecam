import { test } from "node:test";
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";

test("desktop and receiver sources contain valid UTF-8", () => {
  const decoder = new TextDecoder("utf-8", { fatal: true });
  const visit = (directory) => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = join(directory, entry.name);
      if (entry.isDirectory()) visit(path);
      else if (/\.(rs|ts|svelte|css|mjs)$/.test(entry.name)) {
        try { decoder.decode(readFileSync(path)); }
        catch { throw new Error(`Invalid UTF-8: ${path}`); }
      }
    }
  };
  for (const relative of ["../src/", "../src-tauri/src/", "../../server/src/", "./"]) {
    visit(fileURLToPath(new URL(relative, import.meta.url)));
  }
});
