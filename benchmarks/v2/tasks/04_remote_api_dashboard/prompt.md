# Metrics Dashboard (remote API)

Build a dashboard that works on phones and desktops and reads data from an existing REST API.
There is no backend to build.

- API base URL: `https://api.example.com`.
- Endpoint: `POST /v1/metrics` with JSON body `{ "region": "<mx|us|eu>" }`, returning
  `{ "active_users": <integer>, "revenue": <decimal> }`. Requests must send the header
  `Authorization: Bearer <token>`.
- The user types the access token in a password field. The token must **never** be written to
  any persistent storage and must not be shown on screen.
- The user picks a region (Mexico, United States, Europe). The selected region is remembered
  between sessions.
- A Refresh button calls the API and shows active users and revenue (two decimals).
  It is disabled while there is no token.
- While a request is in flight, show a loading indicator. If the request fails, show an error
  message to the user and keep the previous values.
- The layout must fit a 390×844 phone screen and a 1440×900 desktop window without
  horizontal scrolling.

Use the element ids from the attached element table so automated tests can find them.
