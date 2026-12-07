import http from "node:http";

const round2 = (v) => Math.round(v * 100) / 100;

function sendJson(res, status, data) {
  const payload = JSON.stringify(data);
  res.writeHead(status, { "Content-Type": "application/json" });
  res.end(payload);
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
    return sendJson(res, 200, { status: "ok", service: "quote-api" });
  }
  if (req.method === "POST" && url.pathname === "/v1/quote") {
    let body;
    try { body = await readJson(req); }
    catch { return sendJson(res, 400, { error: "invalid_json" }); }
    const sku = String(body.sku ?? "").trim().toUpperCase();
    const qty = Number(body.qty);
    const unitPrice = Number(body.unit_price);
    const taxRate = Number(body.tax_rate);
    if (!sku || !Number.isInteger(qty) || qty <= 0 || Number.isNaN(unitPrice) || unitPrice < 0 || Number.isNaN(taxRate) || taxRate < 0) {
      return sendJson(res, 400, { error: "invalid_quote_input" });
    }
    const subtotal = round2(qty * unitPrice);
    const tax = round2(subtotal * taxRate);
    const total = round2(subtotal + tax);
    return sendJson(res, 200, { sku, qty, subtotal, tax, total });
  }
  sendJson(res, 404, { error: "not_found" });
});

server.listen(18081, "0.0.0.0");
