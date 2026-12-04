"""Deterministic local inference fixture; NOT an MCP server or hardware adapter."""

import json
import re
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def catalog_tool(tools, suffix):
    for tool in tools:
        if tool.get("type") == "namespace" and tool.get("name") == "mcp__dutkit":
            return tool["name"] + "." + catalog_tool(tool.get("tools", []), suffix)
        function = tool.get("function", tool)
        name = function.get("name", "")
        if name.endswith(suffix):
            return name
    raise ValueError(f"{suffix} missing from the actual client's model-visible catalog")


def health_tool(tools):
    return catalog_tool(tools, "lab_health")


def tool_summary(tools):
    return [{key: value for key, value in {
        "type": tool.get("type"), "name": tool.get("name"),
        "function_name": tool.get("function", {}).get("name"),
        "tools": tool_summary(tool.get("tools", [])),
    }.items() if value} for tool in tools]


def find_envelope(value, error_code=None):
    """Require the product envelope, not merely a model's assertion of success."""
    if isinstance(value, str):
        # Codex 0.172.0 wraps real function outputs with this timing header.
        # Strip only the observed anchored wrapper, never arbitrary prose.
        wrapped = re.fullmatch(r"Wall time: [0-9]+(?:\.[0-9]+)? seconds\nOutput:\n(.*)",
                               value, flags=re.DOTALL)
        if wrapped:
            value = wrapped.group(1)
        try:
            return find_envelope(json.loads(value), error_code)
        except (ValueError, TypeError):
            return None
    if isinstance(value, dict):
        if "request_id" in value and (
            (error_code is None and value.get("ok") is True and "data" in value)
            or (error_code is not None and value.get("ok") is False
                and isinstance(value.get("error"), dict) and value["error"].get("code") == error_code)
        ):
            return value
        return next((found for v in value.values() if (found := find_envelope(v, error_code))), None)
    if isinstance(value, list):
        return next((found for v in value if (found := find_envelope(v, error_code))), None)
    return None


def successful_envelope(value):
    return find_envelope(value) is not None


class LocalLLM:
    def __init__(self, smoke=False, tool="lab_health", arguments=None, steps=None):
        self.smoke = smoke
        self.tool = tool
        self.arguments = arguments or {}
        self.catalog = []
        self.results = []
        self.errors = []
        self.requests = 0
        self.offered_tools = []
        fixture = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass  # Never log headers, bodies, or bearer tokens.

            def do_POST(self):
                try:
                    length = int(self.headers.get("Content-Length", "0"))
                    if not 0 < length <= 4 * 1024 * 1024:
                        raise ValueError("inference request size rejected")
                    if self.headers.get("Content-Encoding", "identity") != "identity":
                        raise ValueError("fixture requires uncompressed inference JSON")
                    body = json.loads(self.rfile.read(length))
                    fixture.offered_tools.append(tool_summary(body.get("tools", [])))
                    fixture.requests += 1
                    if fixture.requests > 6:
                        raise ValueError("inference request budget exceeded")
                    responses = self.path == "/v1/responses"
                    if self.path not in ("/v1/responses", "/v1/chat/completions"):
                        raise ValueError("unexpected local inference route")
                    items = body.get("input", []) if responses else body.get("messages", [])
                    results = [item for item in items if isinstance(item, dict) and (
                        item.get("type") in ("function_call_output", "mcp_tool_call_output")
                        or item.get("role") == "tool"
                    )]
                    if steps is not None and body.get("tools"):
                        # Chat Completions sends the whole conversation on each turn.
                        # Handle only the new result, before choosing the next call.
                        completed = len(fixture.results)
                        if len(results) != len(fixture.catalog) or len(results) not in (completed, completed + 1):
                            raise ValueError("unexpected scripted tool result count")
                        if len(results) > completed:
                            _, _, error_code = steps[completed]
                            result = results[-1]
                            if result.get("tool_call_id") != f"call_fixture_{completed + 1}":
                                raise ValueError("scripted tool result has the wrong call ID")
                            if not find_envelope(result, error_code):
                                raise ValueError("scripted tool returned an unexpected envelope")
                            fixture.results.append(result)
                        name = None
                        if len(results) < len(steps):
                            step_tool, step_arguments, _ = steps[len(results)]
                            name = catalog_tool(body["tools"], step_tool)
                            fixture.arguments = (step_arguments(find_envelope(results[-1])["data"])
                                                 if callable(step_arguments) else step_arguments)
                            fixture.catalog.append(name)
                    else:
                        if results:
                            fixture.results.extend(results)
                        # OpenCode can separately generate a title without tools.
                        call = not fixture.smoke and not results and bool(body.get("tools"))
                        name = catalog_tool(body.get("tools", []), fixture.tool) if call else None
                        if name:
                            fixture.catalog.append(name)
                    events = fixture.response_events(name) if responses else fixture.chat_events(name)
                    self.send_response(200)
                    self.send_header("Content-Type", "text/event-stream")
                    self.send_header("Connection", "close")
                    self.end_headers()
                    for event in events:
                        if responses:
                            self.wfile.write(f"event: {event['type']}\n".encode())
                        self.wfile.write(("data: " + json.dumps(event) + "\n\n").encode())
                    if not responses:
                        self.wfile.write(b"data: [DONE]\n\n")
                    self.wfile.flush()
                except (ValueError, KeyError, TypeError) as error:
                    fixture.errors.append(str(error))
                    self.send_error(400, "local inference fixture rejected request")

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    @property
    def url(self):
        return f"http://127.0.0.1:{self.server.server_port}/v1"

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=3)

    def chat_events(self, name):
        delta = {"role": "assistant", "content": "fixture complete"}
        if name:
            delta = {"role": "assistant", "tool_calls": [{"index": 0, "id": f"call_fixture_{len(self.catalog)}",
                     "type": "function", "function": {"name": name, "arguments": json.dumps(self.arguments)}}]}
        base = {"id": "chatcmpl-fixture", "object": "chat.completion.chunk", "created": 0,
                "model": "fixture"}
        return [dict(base, choices=[{"index": 0, "delta": delta, "finish_reason": None}]),
                dict(base, choices=[{"index": 0, "delta": {},
                                     "finish_reason": "tool_calls" if name else "stop"}])]

    def response_events(self, name):
        item = ({"type": "function_call", "id": "fc_health", "call_id": "call_health",
                 "name": name, "arguments": json.dumps(getattr(self, "arguments", {})), "status": "completed"} if name else
                {"type": "message", "id": "msg_fixture", "role": "assistant",
                 "status": "completed", "content": [{"type": "output_text",
                    "text": "fixture complete", "annotations": []}]})
        if name and "." in name:
            # Codex 0.172.0 advertises Responses namespaces. Its pinned official
            # ResponseItem::FunctionCall has separate namespace and name fields.
            item["namespace"], item["name"] = name.rsplit(".", 1)
        response = {"id": "resp_fixture", "object": "response", "created_at": 0,
                    "status": "completed", "model": "fixture", "output": [item],
                    "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}}
        events = [{"type": "response.created", "response": dict(response, output=[], status="in_progress")},
                  {"type": "response.output_item.added", "output_index": 0, "item": item}]
        if not name:
            events += [{"type": "response.content_part.added", "item_id": "msg_fixture",
                        "output_index": 0, "content_index": 0, "part": item["content"][0]},
                       {"type": "response.output_text.delta", "item_id": "msg_fixture",
                        "output_index": 0, "content_index": 0, "delta": "fixture complete"}]
        events += [{"type": "response.output_item.done", "output_index": 0, "item": item},
                   {"type": "response.completed", "response": response}]
        return [dict(event, sequence_number=i) for i, event in enumerate(events)]
