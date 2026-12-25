// Shows site/dist on this computer: `node site/serve.mjs [port]`.
import { createReadStream, statSync } from "node:fs";
import { createServer } from "node:http";
import { extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import { createGzip } from "node:zlib";

const root = fileURLToPath(new URL("dist", import.meta.url));
const port = Number(process.argv[2] ?? 4600);
const types = {
  ".html": "text/html; charset=utf-8",
  ".xml": "text/xml",
  ".txt": "text/plain",
  ".jpg": "image/jpeg",
  ".png": "image/png",
  ".webp": "image/webp",
  ".mp4": "video/mp4",
  ".woff2": "font/woff2",
};

createServer((request, response) => {
  let path;
  let size;
  try {
    path = normalize(join(root, decodeURIComponent(request.url.split("?")[0])));
    if (!path.startsWith(root)) throw new Error("outside the site");
    if (statSync(path).isDirectory()) path = join(path, "index.html");
    size = statSync(path).size;
  } catch {
    response.writeHead(404).end();
    return;
  }
  const headers = { "content-type": types[extname(path)] ?? "application/octet-stream", "accept-ranges": "bytes" };
  if (path.includes("assets")) headers["cache-control"] = "public, max-age=31536000, immutable";
  // Browsers ask for videos in pieces.
  const range = /^bytes=(\d+)-(\d*)$/.exec(request.headers.range ?? "");
  if (range) {
    const start = Number(range[1]);
    const end = Math.min(range[2] ? Number(range[2]) : size - 1, size - 1);
    if (start > end) {
      response.writeHead(416, { "content-range": `bytes */${size}` }).end();
      return;
    }
    response.writeHead(206, { ...headers, "content-range": `bytes ${start}-${end}/${size}`, "content-length": end - start + 1 });
    createReadStream(path, { start, end }).pipe(response);
  } else if (extname(path) === ".html" && /gzip/.test(request.headers["accept-encoding"] ?? "")) {
    response.writeHead(200, { ...headers, "content-encoding": "gzip" });
    createReadStream(path).pipe(createGzip()).pipe(response);
  } else {
    response.writeHead(200, { ...headers, "content-length": size });
    createReadStream(path).pipe(response);
  }
}).listen(port, "127.0.0.1", () => console.log(`http://localhost:${port}/`));
