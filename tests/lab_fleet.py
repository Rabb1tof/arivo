"""Two-VM checks, called from the isolated lab harness. Keep invites off logs."""
from lab_services import connect
import sys
import time
import uuid


def remote(p):
    for _ in range(30):
        devices = p.send("panel/nodes")
        for device in devices:
            if device.get("name") == "qa-edge" and device["online"] and device["snapshot"]["ts"]:
                return device
        time.sleep(1)
    raise RuntimeError("The test agent did not connect")


def main():
    panel = connect()
    if sys.argv[1] == "invite":
        if sys.stdout.isatty():
            raise SystemExit("Pass this one-time code to the agent's stdin")
        data = panel.send("panel/invite", {"name": "qa-edge", "local": True,
                                           "address": "127.0.0.1:8732", "control": True, "updates": True})
        print(data["code"])
        return
    device = remote(panel)
    prefix = "nodes/" + device["id"] + "/"
    if sys.argv[1] == "revoke":
        panel.send("panel/revoke", {"id": device["id"]})
        assert all(v["id"] != device["id"] for v in panel.send("panel/nodes"))
        panel.send(prefix + "overview", expected=400)
        print("ok  agent_revocation_closes_access")
        return
    assert device["snapshot"]["host"]["name"] == "arivo-lab-3"
    assert device["control"] is False
    data = panel.send(prefix + "overview")
    assert data["host"]["name"] == "arivo-lab-3"
    assert data["host"]["cores"] == 1
    assert panel.send(prefix + "services")["items"]
    panel.send(prefix + "deploy", {"request_id": str(uuid.uuid4())}, expected=400)
    print("ok  mTLS_agent_observation_only")
    print("agent rss", panel.send(prefix + "usage")["rss"])


if __name__ == "__main__":
    main()
