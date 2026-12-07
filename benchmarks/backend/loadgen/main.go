package main

import (
	"bytes"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"math"
	"net/http"
	"os"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

type Result struct {
	URL           string  `json:"url"`
	Method        string  `json:"method"`
	Concurrency   int     `json:"concurrency"`
	DurationSec   float64 `json:"duration_sec"`
	TotalRequests int64   `json:"total_requests"`
	Errors        int64   `json:"errors"`
	RPS           float64 `json:"rps"`
	AvgMs         float64 `json:"avg_ms"`
	P50Ms         float64 `json:"p50_ms"`
	P95Ms         float64 `json:"p95_ms"`
	P99Ms         float64 `json:"p99_ms"`
}

type headerFlags []string

func (h *headerFlags) String() string { return strings.Join(*h, ",") }
func (h *headerFlags) Set(v string) error {
	*h = append(*h, v)
	return nil
}

func percentile(sorted []float64, p float64) float64 {
	if len(sorted) == 0 {
		return 0
	}
	idx := int(math.Ceil(p/100.0*float64(len(sorted)))) - 1
	if idx < 0 {
		idx = 0
	}
	if idx >= len(sorted) {
		idx = len(sorted) - 1
	}
	return math.Round(sorted[idx]*1000) / 1000
}

func main() {
	urlFlag := flag.String("url", "", "Target URL")
	methodFlag := flag.String("method", "GET", "HTTP method")
	bodyFlag := flag.String("body", "", "Request body")
	bodyFileFlag := flag.String("body-file", "", "Path to request body file")
	concFlag := flag.Int("c", 16, "Concurrency")
	durFlag := flag.Duration("d", 3*time.Second, "Test duration")
	warmupFlag := flag.Duration("warmup", 500*time.Millisecond, "Warmup duration")
	var hdrs headerFlags
	flag.Var(&hdrs, "H", "Header Key:Value (repeatable)")
	flag.Parse()

	if *urlFlag == "" {
		fmt.Fprintln(os.Stderr, "missing -url")
		os.Exit(1)
	}

	parsedHeaders := make([][2]string, 0, len(hdrs))
	for _, h := range hdrs {
		parts := strings.SplitN(h, ":", 2)
		if len(parts) == 2 {
			parsedHeaders = append(parsedHeaders, [2]string{strings.TrimSpace(parts[0]), strings.TrimSpace(parts[1])})
		}
	}

	transport := &http.Transport{
		MaxIdleConns:        *concFlag * 2,
		MaxIdleConnsPerHost: *concFlag * 2,
		IdleConnTimeout:     30 * time.Second,
	}
	client := &http.Client{
		Transport: transport,
		Timeout:   5 * time.Second,
	}

	bodyBytes := []byte(*bodyFlag)
	if *bodyFileFlag != "" {
		b, err := os.ReadFile(*bodyFileFlag)
		if err != nil {
			fmt.Fprintf(os.Stderr, "failed to read body-file: %v\n", err)
			os.Exit(1)
		}
		bodyBytes = b
	}
	doReq := func() (float64, bool) {
		var bodyReader io.Reader
		if len(bodyBytes) > 0 {
			bodyReader = bytes.NewReader(bodyBytes)
		}
		req, err := http.NewRequest(*methodFlag, *urlFlag, bodyReader)
		if err != nil {
			return 0, false
		}
		if len(bodyBytes) > 0 {
			req.Header.Set("Content-Type", "application/json")
		}
		for _, kv := range parsedHeaders {
			req.Header.Set(kv[0], kv[1])
		}
		t0 := time.Now()
		resp, err := client.Do(req)
		if err != nil {
			return 0, false
		}
		_, _ = io.Copy(io.Discard, resp.Body)
		_ = resp.Body.Close()
		ms := float64(time.Since(t0).Microseconds()) / 1000.0
		return ms, resp.StatusCode >= 200 && resp.StatusCode < 300
	}

	// Warmup
	if *warmupFlag > 0 {
		endWarmup := time.Now().Add(*warmupFlag)
		var wwg sync.WaitGroup
		for i := 0; i < *concFlag; i++ {
			wwg.Add(1)
			go func() {
				defer wwg.Done()
				for time.Now().Before(endWarmup) {
					_, _ = doReq()
				}
			}()
		}
		wwg.Wait()
	}

	// Timed benchmark
	var total int64
	var errs int64
	latSlices := make([][]float64, *concFlag)
	start := time.Now()
	deadline := start.Add(*durFlag)

	var wg sync.WaitGroup
	for i := 0; i < *concFlag; i++ {
		wg.Add(1)
		go func(worker int) {
			defer wg.Done()
			local := make([]float64, 0, 2048)
			for time.Now().Before(deadline) {
				ms, ok := doReq()
				atomic.AddInt64(&total, 1)
				if ok {
					local = append(local, ms)
				} else {
					atomic.AddInt64(&errs, 1)
				}
			}
			latSlices[worker] = local
		}(i)
	}
	wg.Wait()
	elapsed := time.Since(start).Seconds()

	allLats := make([]float64, 0, total)
	var sum float64
	for _, s := range latSlices {
		for _, v := range s {
			allLats = append(allLats, v)
			sum += v
		}
	}
	sort.Float64s(allLats)
	avg := 0.0
	if len(allLats) > 0 {
		avg = math.Round((sum/float64(len(allLats)))*1000) / 1000
	}

	res := Result{
		URL:           *urlFlag,
		Method:        *methodFlag,
		Concurrency:   *concFlag,
		DurationSec:   math.Round(elapsed*1000) / 1000,
		TotalRequests: total,
		Errors:        errs,
		RPS:           math.Round((float64(total)/elapsed)*10) / 10,
		AvgMs:         avg,
		P50Ms:         percentile(allLats, 50),
		P95Ms:         percentile(allLats, 95),
		P99Ms:         percentile(allLats, 99),
	}
	enc := json.NewEncoder(os.Stdout)
	_ = enc.Encode(res)
}
