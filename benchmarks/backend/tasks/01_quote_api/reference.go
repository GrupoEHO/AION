package main

import (
	"encoding/json"
	"log"
	"math"
	"net/http"
	"strings"
)

type HealthResp struct {
	Status  string `json:"status"`
	Service string `json:"service"`
}

type QuoteReq struct {
	SKU       string  `json:"sku"`
	Qty       int     `json:"qty"`
	UnitPrice float64 `json:"unit_price"`
	TaxRate   float64 `json:"tax_rate"`
}

type QuoteResp struct {
	SKU      string  `json:"sku"`
	Qty      int     `json:"qty"`
	Subtotal float64 `json:"subtotal"`
	Tax      float64 `json:"tax"`
	Total    float64 `json:"total"`
}

func round2(v float64) float64 {
	return math.Round(v*100) / 100
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func main() {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /v1/health", func(w http.ResponseWriter, r *http.Request) {
		writeJSON(w, http.StatusOK, HealthResp{Status: "ok", Service: "quote-api"})
	})
	mux.HandleFunc("POST /v1/quote", func(w http.ResponseWriter, r *http.Request) {
		var req QuoteReq
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid_json"})
			return
		}
		sku := strings.ToUpper(strings.TrimSpace(req.SKU))
		if sku == "" || req.Qty <= 0 || req.UnitPrice < 0 || req.TaxRate < 0 {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid_quote_input"})
			return
		}
		sub := round2(float64(req.Qty) * req.UnitPrice)
		tax := round2(sub * req.TaxRate)
		tot := round2(sub + tax)
		writeJSON(w, http.StatusOK, QuoteResp{
			SKU:      sku,
			Qty:      req.Qty,
			Subtotal: sub,
			Tax:      tax,
			Total:    tot,
		})
	})
	log.Fatal(http.ListenAndServe(":18081", mux))
}
