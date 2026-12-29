// Stand-in for the AlwaysOn API, with the contract of
// backend/internal/api/upload_resumable.go.
import { createServer } from "node:http";

export const KEY = "00000000-0000-0000-0000-000000000000.testkey";

export async function start() {
  const uploads = new Map();
  const finished = [];
  const server = { free: 50e9, offline: false, slow: 0, tier: "pro" };
  const http = createServer(async (req, res) => {
    const chunks = [];
    if (server.offline) return req.socket.destroy();
    try {
      for await (const c of req) {
        chunks.push(c);
        if (server.slow) await new Promise((r) => setTimeout(r, server.slow));
      }
    } catch {
      return; // the app was killed while sending
    }
    const body = Buffer.concat(chunks);
    const url = new URL(req.url, "http://x");
    const reply = (status, data, message = "ok") => res.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify({ success: status < 400, message, data }));
    if (req.headers["x-api-key"] !== KEY) return reply(401, null, "invalid API key");
    if (url.pathname === "/api/user/me") return reply(200, { id: "u", username: "tester", tier: server.tier, storage_used_bytes: 100e9 - server.free, storage_limit_bytes: 100e9 });
    const state = (u) => ({ upload_id: u.id, offset: u.data.length, size: u.size, chunk_size: 1 << 20 });
    if (req.method === "POST" && url.pathname === "/api/media/uploads") {
      const r = JSON.parse(body);
      let u = [...uploads.values()].find((u) => u.fingerprint === r.fingerprint && u.size === r.size);
      if (!u) uploads.set(`up${uploads.size}`, (u = { id: `up${uploads.size}`, data: Buffer.alloc(0), ...r }));
      return reply(200, state(u));
    }
    const u = uploads.get(url.pathname.split("/")[4]);
    if (!u) return reply(404, null, "upload not found or expired");
    if (req.method === "PATCH") {
      if (Number(url.searchParams.get("offset")) !== u.data.length) return reply(409, state(u), "wrong offset");
      u.data = Buffer.concat([u.data, body]);
      return reply(200, state(u));
    }
    if (req.method === "DELETE") return uploads.delete(u.id), reply(200, null);
    if (url.pathname.endsWith("/complete")) {
      uploads.delete(u.id);
      finished.push(u);
      return reply(200, { media_id: u.id, status: "pending" });
    }
    reply(200, state(u));
  });
  await new Promise((r) => http.listen(0, "127.0.0.1", r));
  const api = `http://127.0.0.1:${http.address().port}`;
  return { http, api, server, uploads, finished };
}
