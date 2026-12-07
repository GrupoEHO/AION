package main

import (
	"encoding/json"
	"log"
	"net/http"
	"os"
	"strings"
	"sync"
)

type EventReq struct {
	Level   string `json:"level"`
	Service string `json:"service"`
	Message string `json:"message"`
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func main() {
	auditFile := os.Getenv("AUDIT_FILE")
	if auditFile == "" {
		auditFile = "audit.log"
	}
	var mu sync.Mutex
	mux := http.NewServeMux()
	mux.HandleFunc("GET /v1/health", func(w http.ResponseWriter, r *http.Request) {
		writeJSON(w, http.StatusOK, map[string]string{"status": "ok", "service": "audit-log"})
	})
	mux.HandleFunc("POST /v1/events", func(w http.ResponseWriter, r *http.Request) {
		var req EventReq
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid_json"})
			return
		}
		lvl := strings.ToUpper(strings.TrimSpace(req.Level))
		svc := strings.TrimSpace(req.Service)
		msg := strings.TrimSpace(req.Message)
		if (lvl != "INFO" && lvl != "WARN" && lvl != "ERROR") || svc == "" || msg == "" {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid_event"})
			return
		}
		mu.Lock()
		f, err := os.OpenFile(auditFile, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0644)
		if err != nil {
			mu.Unlock()
			writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "write_failed"})
			return
		}
		_, err = f.WriteString(lvl + "|" + svc + "|" + msg + "\n")
		_ = f.Close()
		mu.Unlock()
		if err != nil {
			writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "write_failed"})
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"stored": true, "level": lvl, "service": svc})
	})
	mux.HandleFunc("GET /v1/events", func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		data, err := os.ReadFile(auditFile)
		mu.Unlock()
		if os.IsNotExist(err) {
			writeJSON(w, http.StatusOK, map[string]any{"count": 0, "items": []string{}})
			return
		}
		if err != nil {
			writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "read_failed"})
			return
		}
		filter := strings.ToUpper(strings.TrimSpace(r.URL.Query().Get("level")))
		items := make([]string, 0)
		for _, line := range strings.Split(string(data), "\n") {
			t := strings.TrimSpace(line)
			if t == "" {
				continue
			}
			if filter == "" || strings.HasPrefix(t, filter+"|") {
				items = append(items, t)
			}
		}
		writeJSON(w, http.StatusOK, map[string]any{"count": len(items), "items": items})
	})
	log.Fatal(http.ListenAndServe(":18083", mux))
}
