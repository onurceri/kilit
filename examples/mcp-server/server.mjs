// A small MCP server over stdio, without packages. Nothing in it knows about Kilit: it reads
// an environment variable and sends it in a header.
//
//   kilit request DEMO_API_KEY --host api.example.com
//   kilit run -- node server.mjs
import { createInterface } from "node:readline";

const tools = [
  {
    name: "whoami",
    description: "Asks the demo service which account the key belongs to",
    inputSchema: { type: "object", properties: {} },
  },
];

async function whoami() {
  const response = await fetch("https://api.example.com/v1/whoami", {
    headers: { Authorization: `Bearer ${process.env.DEMO_API_KEY}` },
  });
  return { content: [{ type: "text", text: await response.text() }], isError: !response.ok };
}

async function answer({ method, params }) {
  switch (method) {
    case "initialize":
      return {
        protocolVersion: params.protocolVersion,
        capabilities: { tools: {} },
        serverInfo: { name: "kilit-demo", version: "1.0.0" },
      };
    case "ping":
      return {};
    case "tools/list":
      return { tools };
    case "tools/call":
      if (params.name === "whoami") {
        return whoami().catch((error) => ({ content: [{ type: "text", text: error.message }], isError: true }));
      }
  }
}

// One message per line. Those without an id want no answer.
for await (const line of createInterface({ input: process.stdin })) {
  const message = JSON.parse(line);
  if (message.id === undefined) continue;
  const result = await answer(message);
  const rest = result ? { result } : { error: { code: -32601, message: `unknown: ${message.method}` } };
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: message.id, ...rest }) + "\n");
}
