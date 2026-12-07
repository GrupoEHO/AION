package main

import (
	"encoding/json"
	"log"
	"math"
	"net/http"
	"regexp"
	"strings"
)

type LineItem struct {
	SKU   string  `json:"sku"`
	Qty   int     `json:"qty"`
	Price float64 `json:"price"`
}

type OrderReq struct {
	Currency string     `json:"currency"`
	Items    []LineItem `json:"items"`
}

type OrderSummary struct {
	Currency string   `json:"currency"`
	Accepted int      `json:"accepted"`
	Rejected int      `json:"rejected"`
	Subtotal float64  `json:"subtotal"`
	Tax      float64  `json:"tax"`
	Total    float64  `json:"total"`
	SKUs     []string `json:"skus"`
}

var skuRe = regexp.MustCompile(`^[A-Z]{2,4}-[0-9]{3,5}$`)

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
		writeJSON(w, http.StatusOK, map[string]string{"status": "ok", "service": "order-pipeline"})
	})
	mux.HandleFunc("POST /v1/orders/process", func(w http.ResponseWriter, r *http.Request) {
		var req OrderReq
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid_json"})
			return
		}
		curr := strings.ToUpper(strings.TrimSpace(req.Currency))
		if curr == "" {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid_currency"})
			return
		}
		accepted, rejected := 0, 0
		rawSub := 0.0
		skus := make([]string, 0, len(req.Items))
		for _, it := range req.Items {
			sku := strings.ToUpper(strings.TrimSpace(it.SKU))
			if skuRe.MatchString(sku) && it.Qty > 0 && it.Price >= 0 {
				accepted++
				rawSub += float64(it.Qty) * it.Price
				skus = append(skus, sku)
			} else {
				rejected++
			}
		}
		sub := round2(rawSub)
		tax := round2(sub * 0.16)
		tot := round2(sub + tax)
		writeJSON(w, http.StatusOK, OrderSummary{
			Currency: curr,
			Accepted: accepted,
			Rejected: rejected,
			Subtotal: sub,
			Tax:      tax,
			Total:    tot,
			SKUs:     skus,
		})
	})
	log.Fatal(http.ListenAndServe(":18084", mux))
}
