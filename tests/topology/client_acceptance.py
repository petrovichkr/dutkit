"""Copy explicit client executables/sources; run real clients inside compute."""
import hashlib
import json
from pathlib import Path
import shutil
import sys

SOURCES = {"client_run.py": "tests/clients/run.py", "local_llm.py": "tests/clients/local_llm.py"}
ARTIFACTS = ("invocation.stdout", "fixture.json", "catalog.json")


def accept(lab, owned, args, compute, port):
    import run
    # Bun/OpenCode needs more headroom than the Rust daemon. This changes only
    # this case's owned compute container, never the Docker daemon or host.
    run.command(["docker", "update", "--memory=1536m", "--memory-swap=1536m", "--pids-limit=256", lab.containers[compute]])
    for client in ("opencode", "codex"):
        lab.copy(compute, getattr(args, client), "/usr/local/bin/" + client)
        lab.exec(compute, ["chmod", "755", "/usr/local/bin/" + client])
    lab.exec(compute, ["mkdir", "-m", "755", "/fixture/client_sources"])
    hashes = {}
    for name, source in SOURCES.items():
        frozen = owned / name
        shutil.copyfile(run.ROOT / source, frozen)
        hashes[source] = hashlib.sha256(frozen.read_bytes()).hexdigest()
        lab.copy(compute, frozen, "/fixture/client_sources/" + name)
        lab.exec(compute, ["chmod", "644", "/fixture/client_sources/" + name])
    lab.copy(compute, Path(__file__).resolve(), "/fixture/client_acceptance.py")
    lab.exec(compute, ["chmod", "644", "/fixture/client_acceptance.py"])
    lab.exec(compute, ["mkdir", "-m", "700", "/fixture/clients"])
    lab.exec(compute, ["chown", "10001:10001", "/fixture/clients"])
    try:
        result = lab.exec(compute, ["python3", "/fixture/client_acceptance.py", "--inside", str(port)],
                          user="10001:10001", timeout=180)
        report = json.loads(result.stdout)
        report["source_sha256"] = hashes
        return report
    finally:
        for client in ("opencode", "codex"):
            for name in ARTIFACTS:
                path = owned / (client + "-" + name)
                run.command(["docker", "cp", lab.containers[compute] + ":/fixture/clients/" + client + "/" + name, str(path)], expected=None)
                if path.exists():
                    path.chmod(0o600)


def inside(port):
    # No host user home, provider credentials or external inference is used.
    sys.path.insert(0, "/fixture/client_sources")
    from client_run import run_client
    token = Path("/fixture/token").read_text().strip()
    endpoint = f"http://127.0.0.1:{port}/mcp"
    results = [run_client(client, Path("/fixture/clients"), endpoint, token, False)
               for client in ("opencode", "codex")]
    if any(item.get("result") != "PASS" or item.get("scope") != "catalog-and-lab_health" for item in results):
        raise RuntimeError("actual clients did not complete native MCP health calls")
    print(json.dumps({"scope": "actual-clients-over-topology-route", "results": results}))


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] != "--inside":
        raise SystemExit("container-only actual client entrypoint")
    inside(int(sys.argv[2]))
