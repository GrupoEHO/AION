# Leads CRM (two screens)

Build a small sales-leads app with two screens that works on phones and desktops.

- A top navigation bar switches between a **Leads** screen and an **Add lead** screen.
- Each lead has a name, a status (New, Won or Lost) and a deal value in money.
- The app starts with two example leads: "Globex" (Won, 12000) and "Initech" (New, 3000).
- The Leads screen shows:
  - the total number of leads and the number of Won leads (always over all leads, not only
    the visible ones);
  - a search box that filters the list by name as the user types (case-insensitive);
  - the list of matching leads ordered by deal value, highest first.
- The Add lead screen has a name field and a value field (new leads start as New). Saving adds
  the lead and returns to the Leads screen.
- The layout must fit a 390×844 phone screen and a 1440×900 desktop window without
  horizontal scrolling.

Use the element ids from the attached element table so automated tests can find them.

## Element Table

| Element id | Description |
| :--- | :--- |
| `tab_leads` | Navigation item for the Leads screen |
| `tab_add` | Navigation item for the Add lead screen |
| `search_input` | Search box on the Leads screen |
| `total_label` | Total number of leads |
| `won_label` | Number of Won leads |
| `lead_row` | One row per visible lead |
| `name_input` | Lead name field on the Add lead screen |
| `value_input` | Deal value field on the Add lead screen |
| `save_button` | Saves the new lead |
