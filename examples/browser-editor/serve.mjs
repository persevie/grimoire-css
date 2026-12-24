import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { resolve, extname, sep } from "node:path";
import { fileURLToPath } from "node:url";
export async function serve(
  root = resolve(fileURLToPath(new URL(".output", import.meta.url))),
  port = 8873,
) {
  const server = createServer(async (req, res) => {
    try {
      if (req.method !== "GET") {
        res.writeHead(405).end();
        return;
      }
      const name = decodeURIComponent(
        new URL(req.url, "http://localhost").pathname,
      );
      const path = resolve(root, "." + (name === "/" ? "/index.html" : name));
      if (!path.startsWith(root + sep)) {
        res.writeHead(404).end();
        return;
      }
      const data = await readFile(path);
      res.setHeader(
        "Content-Type",
        {
          ".html": "text/html",
          ".mjs": "text/javascript",
          ".js": "text/javascript",
          ".wasm": "application/wasm",
          ".css": "text/css",
        }[extname(path)] || "application/octet-stream",
      );
      res.end(data);
    } catch {
      res.writeHead(404).end();
    }
  });
  await new Promise((ok, fail) => {
    server.once("error", fail);
    server.listen(port, "127.0.0.1", ok);
  });
  return {
    url: `http://127.0.0.1:${server.address().port}`,
    close: () => new Promise((ok) => server.close(ok)),
  };
}
if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const host = await serve();
  console.log(host.url);
  for (const signal of ["SIGTERM", "SIGINT"])
    process.on(signal, async () => {
      await host.close();
      process.exit(0);
    });
}
