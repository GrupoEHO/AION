# Personal Expense Tracker

Build a personal expense tracker that works on phones and desktops.

- The user can add an expense with a title, an amount and a category
  (Food, Transport or Other). After adding, the form is cleared.
- Expenses are kept between sessions (closing and reopening the app keeps them).
- The screen shows how many expenses there are, the total spent and the total spent on Food.
  Money amounts are shown with two decimals.
- Every expense in the list shows its title, category and amount, and can be deleted.
- The layout must fit a 390×844 phone screen and a 1440×900 desktop window without
  horizontal scrolling.

Use the element ids from the attached element table so automated tests can find them.

## Element Table

| Element id | Description |
| :--- | :--- |
| `title_input` | Text field for the expense title |
| `amount_input` | Numeric field for the amount |
| `category_select` | Category picker with values food, transport, other |
| `add_button` | Adds the expense |
| `count_label` | Shows the number of expenses |
| `total_label` | Shows the total spent |
| `food_total_label` | Shows the total spent on food |
| `expense_row` | One row per expense in the list |
| `delete_button` | Delete control inside each expense row |
