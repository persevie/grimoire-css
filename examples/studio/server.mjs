import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { resolve, sep, extname } from "node:path";
import { Grimoire, Tailwind, update } from "./adapters.mjs";
const root = resolve(fileURLToPath(new URL(".", import.meta.url)));
export async function start(port = 8872) {
  const g = new Grimoire(),
    t = new Tailwind();
  let busy = false;
  const server = createServer(async (req, res) => {
    try {
      const url = new URL(req.url, "http://127.0.0.1");
      if (req.method === "POST" && url.pathname === "/api/preview") {
        if (busy) {
          res.writeHead(429).end("Editor busy");
          return;
        }
        busy = true;
        try {
          let text = "";
          for await (const chunk of req) {
            text += chunk;
            if (text.length > 4096) throw Error("Request too large");
          }
          const body = JSON.parse(text);
          const result = await update(body.stack, body.state, g, t);
          res.setHeader("Content-Type", "application/json");
          res.end(JSON.stringify({ ...result, revision: body.revision }));
        } finally {
          busy = false;
        }
        return;
      }
      if (req.method !== "GET") {
        res.writeHead(405).end();
        return;
      }
      const name = decodeURIComponent(
        url.pathname === "/" ? "/index.html" : url.pathname,
      );
      // Serve only the editor files and built delivery, never source/dependencies.
      if (
        !["/index.html", "/editor.css", "/editor.mjs", "/model.mjs"].includes(
          name,
        ) &&
        !/^\/\.output\/(grimoire|tailwind)\/(apps\/site-\d\/(index\.html|site\.css)|packages\/design\/base\.css)$/.test(
          name,
        )
      ) {
        res.writeHead(404).end();
        return;
      }
      const path = resolve(root, "." + name);
      if (!path.startsWith(root + sep)) {
        res.writeHead(404).end();
        return;
      }
      const data = await readFile(path);
      res.setHeader(
        "Content-Type",
        { ".html": "text/html", ".css": "text/css", ".mjs": "text/javascript" }[
          extname(path)
        ],
      );
      res.end(data);
    } catch (error) {
      res
        .writeHead(error.code === "ENOENT" ? 404 : 400, {
          "Content-Type": "application/json",
        })
        .end(JSON.stringify({ error: error.message }));
    }
  });
  server.requestTimeout = 5000;
  server.headersTimeout = 5000;
  await new Promise((ok, fail) => {
    server.once("error", fail);
    server.listen(port, "127.0.0.1", ok);
  });
  return {
    snapshot: (stack) => (stack === "grimoire" ? g : t).snapshot(),
    url: `http://127.0.0.1:${server.address().port}`,
    close: async () => {
      await new Promise((done) => server.close(done));
      g.close();
    },
  };
}
if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const instance = await start(Number(process.env.PORT || 8872));
  console.log(instance.url);
  for (const signal of ["SIGINT", "SIGTERM"])
    process.on(signal, async () => {
      await instance.close();
      process.exit(0);
    });
}
