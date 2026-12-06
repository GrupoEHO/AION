# Task 03: Multi-Screen Leads CRM

Build a 2-screen CRM app with:
1. Top navigation bar switching between a Leads List screen (`#N_scr_list`) and an Add Lead screen (`#N_scr_add`) via a single router.
2. A `#M_Lead{id:str, name:str, status:str, value:f64}` model with 2 seeded leads.
3. Live search input (`FILTER_CONTAINS`), computed won count (`COUNT_WHERE`), and value sorting (`SORT_BY`).
4. Add Lead form that appends a new lead and navigates back to the list screen.
5. Zero layout overflow on `390x844` and `1440x900`.
