// Cloudflare sends its files whole, but Safari only plays a video it can ask
// for in pieces. Only the videos come through here (see wrangler.jsonc).
export default {
  async fetch(request, env) {
    const whole = new Request(request);
    whole.headers.delete("range");
    const response = await env.ASSETS.fetch(whole);
    const headers = new Headers(response.headers);
    headers.set("accept-ranges", "bytes");
    const range = /^bytes=(\d+)-(\d*)$/.exec(request.headers.get("range") ?? "");
    if (!range || request.method !== "GET" || response.status !== 200) {
      return new Response(response.body, { status: response.status, headers });
    }
    const bytes = await response.arrayBuffer();
    const size = bytes.byteLength;
    const start = Number(range[1]);
    const end = Math.min(range[2] ? Number(range[2]) : size - 1, size - 1);
    if (start > end) {
      return new Response(null, { status: 416, headers: { "content-range": `bytes */${size}` } });
    }
    headers.set("content-range", `bytes ${start}-${end}/${size}`);
    headers.set("content-length", String(end - start + 1));
    return new Response(bytes.slice(start, end + 1), { status: 206, headers });
  },
};
