import * as vscode from "vscode";
import {
  LanguageClient,
  LanguageClientOptions,
  ServerOptions,
} from "vscode-languageclient/node";

let client: LanguageClient | undefined;

function createClient(): LanguageClient {
  const command = vscode.workspace
    .getConfiguration("ysa")
    .get<string>("server.path", "ysa");
  const server: ServerOptions = {
    command,
    args: ["lsp"],
  };
  const options: LanguageClientOptions = {
    documentSelector: [{ language: "ysa", scheme: "file" }],
  };

  return new LanguageClient("ysa", "YSA Language Server", server, options);
}

async function restartClient(): Promise<void> {
  try {
    if (client?.needsStop()) {
      await client.stop();
    }
    client = createClient();
    await client.start();
  } catch (error) {
    void vscode.window.showErrorMessage(`YSA LSP failed to start: ${String(error)}`);
  }
}

export async function activate(context: vscode.ExtensionContext): Promise<void> {
  context.subscriptions.push(
    vscode.commands.registerCommand("ysa.restartLsp", restartClient),
  );
  await restartClient();
}

export async function deactivate(): Promise<void> {
  if (client?.needsStop()) {
    await client.stop();
  }
}
