# AION Language Support for VS Code / Antigravity

Provides syntax highlighting (TextMate grammar) plus live diagnostics, go-to-definition (`#N_*`, `#S_*`, `#C_*`, `#E_*`, `#M_*`, `#ACT_*`, `#API_*`, `#FN_*`), and hover signatures powered by `aion lsp`.

## Prerequisites

Make sure `aion` `v0.2.0+` is installed on your `PATH`:

```bash
cargo install --path crates/aion-cli --force
aion --version
```

## Install Locally

```bash
cd editors/vscode-aion
npm install
```

Then either:
- **Symlink into VS Code / Antigravity extensions:**
  ```bash
  ln -s "$(pwd)" ~/.vscode/extensions/grupoeho.aion-lang-0.2.0
  ```
- **Or package as `.vsix`:**
  ```bash
  npx @vscode/vsce package
  code --install-extension aion-lang-0.2.0.vsix
  ```
