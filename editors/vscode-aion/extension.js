const path = require("path");
const vscode = require("vscode");
const { LanguageClient, TransportKind } = require("vscode-languageclient/node");

let client;

function activate(context) {
  const cfg = vscode.workspace.getConfiguration("aion");
  const command = cfg.get("lspPath") || "aion";
  const manifestsDir = (cfg.get("manifestsDir") || "").trim();

  const args = ["lsp"];
  if (manifestsDir.length > 0) {
    args.push("--manifests-dir", manifestsDir);
  }

  const serverOptions = {
    command,
    args,
    transport: TransportKind.stdio,
  };

  const clientOptions = {
    documentSelector: [{ scheme: "file", language: "aion" }],
    synchronize: {
      fileEvents: vscode.workspace.createFileSystemWatcher("**/*.aion"),
    },
  };

  client = new LanguageClient(
    "aionLanguageServer",
    "AION Language Server",
    serverOptions,
    clientOptions
  );

  client.start();
  context.subscriptions.push({
    dispose: () => {
      if (client) {
        return client.stop();
      }
    },
  });
}

function deactivate() {
  if (!client) {
    return undefined;
  }
  return client.stop();
}

module.exports = { activate, deactivate };
