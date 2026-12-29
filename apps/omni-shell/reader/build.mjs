/** Build both editions from the same entry. The caller chooses the output directory. */
import { createRequire } from "node:module";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { delimiter, join, resolve } from "node:path";

const require = createRequire(import.meta.url);
const { build } = require("esbuild");
if (!process.argv[2]) throw new Error("Supply a bundle output directory.");
const output = resolve(process.argv[2]);
await mkdir(output, { recursive: true });
const notices = await readFile(new URL("./THIRD_PARTY.md", import.meta.url), "utf8");
for (const edition of ["reader", "editor"]) {
  const result = await build({
    absWorkingDir: import.meta.dirname,
    entryPoints: ["reader.tsx"],
    nodePaths: process.env.NODE_PATH?.split(delimiter),
    bundle: true,
    minify: true,
    format: "iife",
    platform: "browser",
    jsx: "automatic",
    banner: { js: "/*!\n" + notices + "\n*/" },
    loader: { ".svg": "dataurl" },
    outfile: join(output, edition + ".js"),
    write: false,
    plugins:
      edition === "editor"
        ? [
            {
              name: "editor",
              setup(builder) {
                builder.onResolve({ filter: /^\.\/capabilities$/ }, () => ({
                  path: join(import.meta.dirname, "capabilities.editor.ts"),
                }));
              },
            },
          ]
        : [],
  });
  for (const file of result.outputFiles) {
    if (file.path.endsWith(".css") && edition === "editor") continue;
    await writeFile(file.path, file.contents);
  }
}
