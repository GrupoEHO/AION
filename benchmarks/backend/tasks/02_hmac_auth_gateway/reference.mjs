import http from "node:http";
import crypto from "node:crypto";

const SECRET = process.env.API_SECRET || "";

function hmacHex(data, secret) {
  return crypto.createHmac("sha256", secret).update(data).digest("hex");
}

function sendJson(res, status, data) {
  res.writeHead(status, { "Content-Type": "application/json" });
  res.end(JSON.stringify(data));
}

function readJson(req) {
  return new Promise((resolve, reject) => {
    let buf = "";
    req.on("data", (c) => { buf += c; });
    req.on("end", () => {
      try { resolve(JSON.parse(buf || "{}")); }
      catch (e) { reject(e); }
    });
    req.on("error", reject);
  });
}

function verifyAuth(req) {
  const user = req.headers["x-user"] || "";
  const ts = req.headers["x-timestamp"] || "";
  const sig = req.headers["x-signature"] || "";
  if (!user || !ts || !sig) return null;
  const expected = hmacHex(`${user}:${ts}`, SECRET);
  const a = Buffer.from(sig, "utf8");
  const b = Buffer.from(expected, "utf8");
  if (a.length !== b.length || !crypto.timingSafeEqual(a, b)) return null;
  return user;
}

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url, "http://localhost");
  if (req.method === "GET" && url.pathname === "/v1/health") {
    return sendJson(res, 200, { status: "ok", service: "hmac-gateway" });
  }
  if (req.method === "POST" && url.pathname === "/v1/sign") {
    let body;
    try { body = await readJson(req); }
    catch { return sendJson(res, 400, { error: "invalid_json" }); }
    const signature = hmacHex(`${body.user}:${body.ts}`, SECRET);
    return sendJson(res, 200, { user: body.user, ts: body.ts, signature });
  }
  if (req.method === "GET" && url.pathname === "/v1/me") {
    const user = verifyAuth(req);
    if (!user) return sendJson(res, 401, { error: "invalid_signature" });
    return sendJson(res, 200, { user, verified: true });
  }
  sendJson(res, 404, { error: "not_found" });
});

server.listen(18082, "0.0.0.0");
