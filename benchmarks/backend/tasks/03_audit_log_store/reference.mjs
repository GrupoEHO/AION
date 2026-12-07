import http from "node:http";
import fs from "node:fs";

const AUDIT_FILE = process.env.AUDIT_FILE || "audit.log";
const VALID_LEVELS = new Set(["INFO", "WARN", "ERROR"]);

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

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url, "http://localhost");
  if (req.method === "GET" && url.pathname === "/v1/health") {
    return sendJson(res, 200, { status: "ok", service: "audit-log" });
  }
  if (req.method === "POST" && url.pathname === "/v1/events") {
    let body;
    try { body = await readJson(req); }
    catch { return sendJson(res, 400, { error: "invalid_json" }); }
    const level = String(body.level ?? "").trim().toUpperCase();
    const service = String(body.service ?? "").trim();
    const message = String(body.message ?? "").trim();
    if (!VALID_LEVELS.has(level) || !service || !message) {
      return sendJson(res, 400, { error: "invalid_event" });
    }
    try {
      fs.appendFileSync(AUDIT_FILE, `${level}|${service}|${message}\n`, "utf8");
    } catch {
      return sendJson(res, 500, { error: "write_failed" });
    }
    return sendJson(res, 200, { stored: true, level, service });
  }
  if (req.method === "GET" && url.pathname === "/v1/events") {
    if (!fs.existsSync(AUDIT_FILE)) {
      return sendJson(res, 200, { count: 0, items: [] });
    }
    const filter = (url.searchParams.get("level") || "").trim().toUpperCase();
    const raw = fs.readFileSync(AUDIT_FILE, "utf8");
    const items = raw
      .split("\n")
      .map((l) => l.trim())
      .filter((l) => l.length > 0 && (!filter || l.startsWith(`${filter}|`)));
    return sendJson(res, 200, { count: items.length, items });
  }
  sendJson(res, 404, { error: "not_found" });
});

server.listen(18083, "0.0.0.0");
