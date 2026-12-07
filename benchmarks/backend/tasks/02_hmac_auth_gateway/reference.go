package main

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"log"
	"net/http"
	"os"
)

type ctxKey string

const userKey ctxKey = "user"

type SignReq struct {
	User string `json:"user"`
	TS   string `json:"ts"`
}

func computeHMAC(data, secret string) string {
	mac := hmac.New(sha256.New, []byte(secret))
	mac.Write([]byte(data))
	return hex.EncodeToString(mac.Sum(nil))
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func authMiddleware(secret string, next http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		user := r.Header.Get("X-User")
		ts := r.Header.Get("X-Timestamp")
		sig := r.Header.Get("X-Signature")
		if user == "" || ts == "" || sig == "" {
			writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "missing_auth_headers"})
			return
		}
		expected := computeHMAC(user+":"+ts, secret)
		if !hmac.Equal([]byte(sig), []byte(expected)) {
			writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "invalid_signature"})
			return
		}
		ctx := context.WithValue(r.Context(), userKey, user)
		next(w, r.WithContext(ctx))
	}
}

func main() {
	secret := os.Getenv("API_SECRET")
	mux := http.NewServeMux()
	mux.HandleFunc("GET /v1/health", func(w http.ResponseWriter, r *http.Request) {
		writeJSON(w, http.StatusOK, map[string]string{"status": "ok", "service": "hmac-gateway"})
	})
	mux.HandleFunc("POST /v1/sign", func(w http.ResponseWriter, r *http.Request) {
		var req SignReq
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid_json"})
			return
		}
		sig := computeHMAC(req.User+":"+req.TS, secret)
		writeJSON(w, http.StatusOK, map[string]string{"user": req.User, "ts": req.TS, "signature": sig})
	})
	mux.HandleFunc("GET /v1/me", authMiddleware(secret, func(w http.ResponseWriter, r *http.Request) {
		user, _ := r.Context().Value(userKey).(string)
		writeJSON(w, http.StatusOK, map[string]any{"user": user, "verified": true})
	}))
	log.Fatal(http.ListenAndServe(":18082", mux))
}
