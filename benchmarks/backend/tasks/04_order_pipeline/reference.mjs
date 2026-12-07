import http from "node:http";

const SKU_RE = /^[A-Z]{2,4}-[0-9]{3,5}$/;
const round2 = (v) => Math.round(v * 100) / 100;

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
    return sendJson(res, 200, { status: "ok", service: "order-pipeline" });
  }
  if (req.method === "POST" && url.pathname === "/v1/orders/process") {
    let body;
    try { body = await readJson(req); }
    catch { return sendJson(res, 400, { error: "invalid_json" }); }
    const currency = String(body.currency ?? "").trim().toUpperCase();
    if (!currency) return sendJson(res, 400, { error: "invalid_currency" });
    const items = Array.isArray(body.items) ? body.items : [];
    let accepted = 0;
    let rejected = 0;
    let rawSub = 0;
    const skus = [];
    for (const item of items) {
      const sku = String(item.sku ?? "").trim().toUpperCase();
      const qty = Number(item.qty);
      const price = Number(item.price);
      if (SKU_RE.test(sku) && Number.isInteger(qty) && qty > 0 && !Number.isNaN(price) && price >= 0) {
        accepted += 1;
        rawSub += qty * price;
        skus.push(sku);
      } else {
        rejected += 1;
      }
    }
    const subtotal = round2(rawSub);
    const tax = round2(subtotal * 0.16);
    const total = round2(subtotal + tax);
    return sendJson(res, 200, { currency, accepted, rejected, subtotal, tax, total, skus });
  }
  sendJson(res, 404, { error: "not_found" });
});

server.listen(18084, "0.0.0.0");
