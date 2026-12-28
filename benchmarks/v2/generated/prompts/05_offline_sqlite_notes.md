# Offline Notes

Build an offline notes app that works on phones and desktops without any network.

- Notes are stored on the device so they survive closing and reopening the app.
  Use the platform's standard local database or storage.
- On start, the app loads the existing notes.
- The user types a note and presses Add: the note is saved, appears in the list and the text
  field is cleared. Empty notes are not saved.
- The screen shows how many notes there are and the list of all notes.
- The layout must fit a 390×844 phone screen and a 1440×900 desktop window without
  horizontal scrolling.

Use the element ids from the attached element table so automated tests can find them.

## Element Table

| Element id | Description |
| :--- | :--- |
| `note_input` | Text field for a new note |
| `add_button` | Saves the note |
| `count_label` | Number of notes |
| `note_row` | One row per note |
