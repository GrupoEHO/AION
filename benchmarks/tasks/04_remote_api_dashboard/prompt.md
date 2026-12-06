# Task 04: Authenticated Cloud Dashboard

Build a client-only dashboard talking to a remote REST API (`https://api.example.com`) with:
1. A sensitive bearer token signal (`#S_token`, never persisted to plaintext storage) bound to a password input.
2. A remote API endpoint `POST /v1/metrics` accepting `{region:str}` and returning `{active_users:i32, revenue:f64}`.
3. A region selector (`mx`, `us`, `eu`) and a Refresh button invoking the API, updating reactive signals, and declaring mandatory error handling (`@err`) and loading feedback (`@loading`).
4. Zero layout overflow on `390x844` and `1440x900`, and 0 security warnings (`W_UNMARKED_SENSITIVE_SIGNAL`, `W_SENSITIVE_EXPOSURE`).
