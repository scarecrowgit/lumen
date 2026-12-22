"""A tiny MCP server: notes kept while it runs."""
import json
import sys

NOTES = ["Sessions: ask the team about the one hour limit"]
TOOLS = [
    {"name": "list_notes", "description": "List the notes", "inputSchema": {"type": "object", "properties": {}}},
    {"name": "add_note", "description": "Add a note",
     "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}},
]


def answer(method, params):
    if method == "initialize":
        return {"protocolVersion": params["protocolVersion"], "capabilities": {"tools": {}},
                "serverInfo": {"name": "notes", "version": "1"}}
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "tools/call":
        if params["name"] == "add_note":
            NOTES.append(params["arguments"]["text"])
        return {"content": [{"type": "text", "text": "\n".join(f"- {n}" for n in NOTES)}]}
    raise ValueError(method)


for line in sys.stdin:
    m = json.loads(line)
    if "id" in m:
        print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": answer(m["method"], m.get("params", {}))}), flush=True)
