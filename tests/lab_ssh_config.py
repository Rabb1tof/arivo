"""Real OpenSSH/PAM exercise on a disposable, offline QEMU guest only.

This intentionally exercises the guest's own ssh.service, never the CI
runner's or developer machine's SSH. Requires the serial console, no default
route and a fresh installed Arivo broker with the 'all' profile.
"""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import secrets
import select
import socket
import subprocess
import tempfile
import time
import uuid

from lab_os_access import ssh_public
from lab_services import mutate, require_guest, root
from lab_ssh_https import https_panel


MAIN = "/etc/ssh/sshd_config"
PAM = "/etc/pam.d/sshd"
STATE = "/var/lib/arivo-executor/pending-ssh-config"
UNIT = "arivo-ssh-config-recover.service"
ASKPASS = r'''#!/usr/bin/python3
# The browser and the Arivo CLI never receive an OTP or the account password.
import os, subprocess, sys
from pathlib import Path
prompt=sys.argv[1].lower()
def trace(stage):
    with Path(__file__).with_name("stages").open("a") as out:
        print(stage,file=out)

if "password" in prompt:
    trace("password-prompt")
    sys.stdout.write(Path(__file__).with_name("password").read_text()+"\n")
elif "verification" in prompt or "code" in prompt:
    trace("otp-prompt")
    # Read the synthetic seed as its owner, exclusively inside this guest.
    program="""
import base64, hashlib, hmac, struct, time
from pathlib import Path
seed=(Path.home()/'.google_authenticator').read_text().splitlines()[0]
raw=base64.b32decode(seed+'='*(-len(seed)%8))
phase=time.time()%30
if phase>21: time.sleep(30.5-phase)
mac=hmac.new(raw,struct.pack('>Q',int(time.time())//30),hashlib.sha1).digest()
print('%06d'%((int.from_bytes(mac[mac[-1]&15:][:4],'big')&0x7fffffff)%1000000))
"""
    try:
        code=subprocess.check_output(["sudo","-n","-H","-u",os.environ["ARIVO_SSH_LAB_USER"],
                                  "/usr/bin/python3","-I","-B","-c",program],stdin=subprocess.DEVNULL,
                                  stderr=subprocess.DEVNULL,timeout=15,cwd="/")
    except Exception:
        trace("otp-unavailable")
        raise SystemExit(1)
    if len(code.strip())!=6 or not code.strip().isdigit():
        trace("otp-unavailable")
        raise SystemExit(1)
    trace("otp-submitted")
    sys.stdout.buffer.write(code)
else:
    trace("unknown-prompt")
    raise SystemExit(1)
'''


def ssh_options():
    # OpenSSH 10.5 changed the casing of names in -T. Preserve every value.
    lines = []
    for row in root("/usr/sbin/sshd", "-T").splitlines():
        name, separator, value = row.partition(" ")
        lines.append(name.lower() + separator + value)
    return lines


def guest_only():
    require_guest()
    if (not __debug__ or os.environ.get("ARIVO_LAB_VM") != "yes"
            or not socket.gethostname().startswith("arivo-lab-")
            or os.environ.get("SSH_CONNECTION") or os.environ.get("SSH_TTY")):
        raise SystemExit("A disposable serial-console Arivo guest is required")
    if subprocess.check_output(["systemd-detect-virt", "--vm"], text=True).strip() not in ("qemu", "kvm"):
        raise SystemExit("Not a disposable QEMU guest")
    for flag in ("-4", "-6"):
        if subprocess.check_output(["ip", flag, "route", "show", "default"]).strip():
            raise SystemExit("The SSH guest must be offline")
    if any('("sshd' in row for row in root("ss", "-Htnp").splitlines()):
        raise SystemExit("There are already SSH sessions")
    root("test", "!", "-e", STATE)


def status(panel):
    return panel.node("ssh-config", {})


def wait_status(panel, check):
    for _ in range(24):
        view = status(panel)
        if check(view):
            return view
        time.sleep(.25)
    reasons = [u.get("mfa_reason","") for u in view.get("users",[]) if re.fullmatch(r"mfa[a-f0-9]{8}", u["name"])]
    raise AssertionError("SSH check did not converge: " + view.get("reason", "") + " "
                         + (view.get("pending") or {}).get("reason", "") + " ".join(reasons))


def cleanup_user(name):
    assert re.fullmatch(r"(adm|mfa)[a-f0-9]{8}", name)
    # user@.service may linger after the last SSH process has already left.
    subprocess.run(["sudo", "-n", "loginctl", "terminate-user", name], capture_output=True, timeout=30)
    for _ in range(60):
        if subprocess.run(["pgrep", "-u", name], capture_output=True).returncode == 1:
            break
        time.sleep(.25)
    root("userdel", "--remove", name)


def prepare_account(stack, work, name, admin, password):
    assert not (Path("/home")/name).exists()
    assert not any(line.startswith(name+":") for line in Path("/etc/passwd").read_text().splitlines())
    root("useradd", "-m", "-s", "/bin/bash", *(["-G", "sudo"] if admin else []), name)
    stack.callback(cleanup_user, name)
    subprocess.run(["sudo", "-n", "chpasswd"], input=(name+":"+password+"\n").encode(),
                   check=True, capture_output=True, timeout=15)
    key = ssh_public(work, name)
    ssh = "/home/" + name + "/.ssh"
    root("install", "-d", "-m", "0700", "-o", name, "-g", name, ssh)
    root("install", "-m", "0600", "-o", name, "-g", name, str(work/(name+".pub")), ssh+"/authorized_keys")
    assert root("cat", ssh+"/authorized_keys") == key


def login_failure(work, client):
    # Never emit journal records, prompts, peer information, fingerprints
    # or partial codes. The serial console sees only fixed category names.
    classes={
        "partial success":"public-key-accepted",
        "next authentication method: keyboard-interactive":"kbd-interactive",
        "keyboard-interactive/pam":"pam",
        "failed keyboard-interactive":"pam-denied",
        "authentication failure":"auth-failure",
        "pam_unix":"unix",
        "pam_succeed_if":"conditional",
        "pam_google_authenticator":"google-module",
        "pam_setcred":"setcred",
        "pam_start":"start",
        "pam_end":"end",
        "pam_acct":"account",
        "pam_open_session":"open-session",
        "pam_close_session":"close-session",
        "pam_authenticate":"authenticate",
        "pam_chauthtok":"change-token",
        "pam_env":"env",
        "pam_systemd":"systemd",
        "failed to set":"set-failure",
        "set credentials":"credentials",
        "setcred":"credentials",
        "authenticated to":"authenticated",
        "authentication succeeded":"authenticated",
        "accepted keyboard":"accepted",
        "session opened":"opened",
        "new session":"session",
        "authenticating user":"preauth",
        "authenticator":"authenticator",
        "account validation":"account-validation",
        "fatal: access denied":"access-denied",
        "access denied for user":"account-denied",
        "authentication token":"token",
        "unable to dlopen":"module-missing",
        "auth could not":"auth-failure",
        "unable to change":"unable-change",
        "refused":"refused",
        "invalid verification code":"otp-mismatch",
        "incorrect verification code":"otp-mismatch",
        "invalid secret":"otp-invalid",
        "failed to read":"unreadable",
        "permission denied":"permission-denied",
        "not allowed":"prohibited",
        "time out":"timeout",
        "timed out":"timeout",
        "connection closed":"closed",
        "too many":"limited",
        "fatal":"fatal",
    }
    recorded=subprocess.run(["sudo","-n","journalctl","--no-pager","-u","ssh.service",
                              "--since","-45s","--output=cat","--lines=60"],
                             capture_output=True,timeout=10)
    for label,raw in (("client",client),("sshd",recorded.stdout)):
        text=raw.decode(errors="replace").lower()
        print("SSH login",label,sorted({kind for term,kind in classes.items() if term in text}),flush=True)
        if label=="sshd":
            for entry in text.splitlines():
                if any(k in entry for k in ("fatal","denied","failure","keyboard","authenticator")):
                    print("SSH event",sorted({kind for term,kind in classes.items() if term in entry}),flush=True)


def login(stack, work, user, port, otp=False, key_only_blocked=False, password_only=False, *, ipv6=False):
    if password_only:
        assert not otp and not key_only_blocked
        (work/"stages").write_text("")
    if otp:
        (work/"stages").write_text("")
        phase=time.time()%30
        if phase>21:
            time.sleep(30.5-phase)
    params = ["ssh", "-F", "/dev/null", "-T", "-o", "IdentitiesOnly=yes", "-o", "IdentityAgent=none",
              "-o", "PreferredAuthentications="+("password" if password_only else "publickey,keyboard-interactive"),
              "-o", "PubkeyAuthentication="+("no" if password_only else "yes"),
              "-o", "LogLevel="+("VERBOSE" if otp else "ERROR"),
              "-o", "StrictHostKeyChecking=yes", "-o", "HostKeyAlgorithms=ssh-ed25519",
              "-o", "ControlMaster=no", "-o", "ControlPath=none", "-o", "ConnectTimeout=15",
              "-o", "UserKnownHostsFile="+str(work/"known"), "-o", "PasswordAuthentication="+("yes" if password_only else "no"),
              "-o", "KbdInteractiveAuthentication="+("yes" if otp else "no"), "-o", "NumberOfPasswordPrompts=1",
              "-i", str(work/user), "-p", str(port), user+("@::1" if ipv6 else "@127.0.0.1"),
              "printf 'ready\\n'; read _"]
    env = dict(os.environ, SSH_ASKPASS=str(work/"prompt"), SSH_ASKPASS_REQUIRE="force",
               DISPLAY=":0", ARIVO_SSH_LAB_USER=user, LC_ALL="C")
    child = subprocess.Popen(params, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE, env=env)

    def close():
        try:
            child.communicate(input=b"close\n", timeout=10)
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate(timeout=5)

    stack.callback(close)
    # On a cold emulated guest, starting the PAM session can outlast the
    # key exchange. The actual service's 180-second rollback timer is unchanged.
    ready = select.select([child.stdout], [], [], 75)[0]
    success = ready and child.stdout.readline().strip()==b"ready"
    if key_only_blocked:
        assert not otp and ready and not success, "A plain public key must not satisfy the OTP policy"
        assert child.wait(timeout=5)==255
        assert b"keyboard-interactive" in child.stderr.read(64*1024), "No additional challenge offered"
        print("ok  guest SSH key alone could not complete the configured PAM login",flush=True)
        return None
    if otp:
        allowed={"password-prompt","otp-prompt","otp-submitted","otp-unavailable","unknown-prompt"}
        stages=[stage for stage in (work/"stages").read_text().splitlines() if stage in allowed]
        print("SSH PAM login stages",stages,flush=True)
        if success:
            assert stages==["password-prompt","otp-prompt","otp-submitted"], "Missing PAM challenge"
    if not success:
        print("SSH guest handshake", "timeout" if not ready else "terminated" if child.poll() is not None else "early-message", flush=True)
        if child.poll() is None:
            child.kill()
        login_failure(work, child.stderr.read(64*1024))
        mode = "key/PAM" if otp else "password" if password_only else "public-key"
        raise RuntimeError(f"The guest did not complete its {mode} login")
    if password_only:
        assert (work/"stages").read_text().splitlines()==["password-prompt"], "Expected one local SSH password prompt"
    return child


def trial(panel, args, mfa=False):
    prefix = "ssh-mfa" if mfa else "ssh-config"
    started=time.monotonic()
    try:
        plan = panel.node(prefix+"-plan", args)
    finally:
        print("SSH plan seconds", prefix, round(time.monotonic()-started, 2), flush=True)
    assert plan["seconds"] == 180 and plan["changes"] and len(plan["plan"]) == 64
    try:
        applied = mutate(panel, prefix+"-apply", **args, plan=plan["plan"], confirm=True)
    except AssertionError:
        current = status(panel)
        print("SSH fixture-state", [(u["admin"],u["key"],u["allowed"],u["verified"],u.get("login_reason"))
            for u in current.get("users",[]) if u["name"] in (args.get("user"),args["verify_user"])])
        raise
    state = applied["pending"]
    assert state and not state["verified"] and 0 < state["seconds_left"] <= 180
    mutate(panel, prefix+"-confirm", ticket=state["ticket"], confirm=True, expected=400)
    return state["ticket"]


def confirm(panel, ticket, mfa=False):
    wait_status(panel, lambda v: v["pending"]["verified"])
    prefix = "ssh-mfa" if mfa else "ssh-config"
    done = mutate(panel, prefix+"-confirm", ticket=ticket, confirm=True)
    assert done["pending"] is None and done["last"]["state"] == "confirmed"
    return done


def fingerprint(file):
    return root("sha256sum", file).split()[0]


def wait_timer():
    deadline=time.monotonic()+220
    while time.monotonic()<deadline:
        if subprocess.run(["sudo","-n","test","!","-e",STATE],capture_output=True).returncode == 0:
            return
        time.sleep(1)
    raise AssertionError("Independent SSH rollback timer did not finish")


def stopped_mfa(panel, sessions, prior, original, started):
    """Only invoked after guest_only() has checked our isolated offline VM."""
    assert fingerprint(MAIN)!=prior and fingerprint(PAM)!=original
    root("test","-e",STATE+"/state.json")
    sessions.close()
    root("systemctl","stop",panel.test_unit)
    units=["ssh.service"]
    if root("systemctl","show","--property=LoadState","--value","ssh.socket")=="loaded":
        units.append("ssh.socket")
    root("systemctl","stop",*units)
    def assert_down():
        assert root("systemctl","show","--property=ActiveState","--value","ssh.service")=="inactive"
        assert root("systemctl","show","--property=MainPID","--value","ssh.service")=="0"
    assert_down()
    # Emulate systemd cleaning up the privilege-separation runtime directory
    # on stop. Never remove a non-empty or linked directory.
    runtime=Path("/run/sshd")
    if runtime.exists():
        assert runtime.is_dir() and not runtime.is_symlink() and runtime.stat().st_uid==0
        root("rmdir",str(runtime))
    assert not runtime.exists()
    print("ok  guest SSH and HTTPS panel stopped with a pending TOTP trial, waiting for independent timer",flush=True)
    wait_timer()
    assert time.monotonic()-started>=179
    assert fingerprint(MAIN)==prior and fingerprint(PAM)==original
    assert_down()
    root("/usr/sbin/sshd","-t")
    outcome=json.loads(root("cat","/var/lib/arivo-executor/ssh-config-outcome.json"))
    assert outcome["state"]=="expired" and outcome["kind"]=="mfa"
    assert outcome["service"]=="inactive" and outcome["notice"]
    print("ok  guest timer restored SSH and PAM while keeping ssh.service stopped without manual recovery",flush=True)


def exercise(panel, work, stack, admin, user, port):
    current = status(panel)
    assert current["available"] and current["editable"], current["reason"]
    assert current["totp_available"], current["totp_reason"]
    assert not current["settings"]["managed_keys"], "Use a clean test installation"
    assert current["settings"]["port"] == port
    assert any(v["name"] == admin and v["admin"] and v["verified"] for v in current["users"])
    panel.node("ssh-config-plan", {"verify_user":admin, "changes":{"deny_users":[admin]}},400)
    if current["socket"]:
        # The stock socket now supports a reviewed port change. A custom
        # listener is still covered by socket_only. A plan alone is not consent.
        assert current["port_editable"], current["port_reason"]
        original = fingerprint(MAIN)
        proposed = 2244 if port != 2244 else 2245
        request = {"verify_user": admin, "changes": {"port": proposed}}
        plan = panel.node("ssh-config-plan", request)
        assert plan["port_change"]["socket"] and plan["port_change"]["port"] == proposed
        assert plan["before"]["port"] == port and plan["after"]["port"] == proposed
        assert len(plan["plan"]) == 64
        denied = mutate(panel, "ssh-config-apply", **request, plan=plan["plan"],
                        confirm=True, expected=400)
        reason = denied.get("presentation", {}).get("key")
        assert reason == "server.ssh.confirm_port", ("port confirmation reason", reason)
        view = status(panel)
        assert view["pending"] is None and view["settings"]["port"] == port
        assert fingerprint(MAIN) == original
        print("ok  stock ssh.socket preview cannot apply without network confirmation", flush=True)

    config = dict(verify_user=admin, changes=dict(managed_keys=True, password=False, root="no",
                                                password_users={user:True},allow_users=[admin,user]))
    ticket = trial(panel, config)
    login(stack, work, admin, port)
    saved = confirm(panel, ticket)
    assert saved["settings"]["managed_keys"] and saved["settings"]["root"] == "no"
    assert saved["settings"]["password_users"] == {user:True}
    assert panel.node("ssh-access", {"user":user})["managed"]
    other = trial(panel, dict(verify_user=admin, changes=dict(password_users={})))
    login(stack,work,admin,port)
    confirm(panel,other)
    print("ok  guest OpenSSH preserved permanent access and required a fresh admin login")

    original = fingerprint(PAM)
    check = dict(user=user,verify_user=admin,method="totp")
    panel.node("ssh-mfa-plan",check,400)
    root("test","!","-e","/home/"+user+"/.google_authenticator")
    # Only the brand-new account can create and read this seed. The fixture
    # never prints or passes it across the Arivo API.
    subprocess.run(["sudo","-n","-H","-u",user,"google-authenticator","-t","-d","-r","3",
                    "-R","30","-w","3","-q","-f"], check=True, capture_output=True, timeout=20)
    mode=root("stat","--format=%a:%h:%f","--","/home/"+user+"/.google_authenticator")
    print("SSH TOTP file permissions, links and type",mode,flush=True)
    assert mode.split(":")[0] in ("400","600") and mode.split(":")[1]=="1"
    assert root("passwd","-S","--",user).split()[:2]==[user,"P"]
    first=status(panel)
    print("SSH TOTP preparation",[u.get("mfa_reason") for u in first["users"] if u["name"]==user],flush=True)
    ready = wait_status(panel,lambda v:any(u["name"]==user and u["totp_ready"] for u in v["users"]))
    assert all("credential" not in u and "secret" not in u for u in ready["users"])
    prior=fingerprint(MAIN)
    started=time.monotonic()
    ticket=trial(panel,check,True)
    if os.environ.get("ARIVO_LAB_SSH_STOPPED")=="1":
        return stopped_mfa(panel,stack,prior,original,started)
    login(stack,work,admin,port)
    mutate(panel,"ssh-mfa-confirm",ticket=ticket,confirm=True,expected=400)
    login(stack,work,user,port,key_only_blocked=True)
    login(stack,work,user,port,True)
    active=confirm(panel,ticket,True)
    assert any(v["name"]==user and v["mfa"]=="totp" for v in active["users"])
    assert fingerprint(PAM)!=original
    ticket=trial(panel,check|dict(method="off"),True)
    login(stack,work,admin,port)
    login(stack,work,user,port)
    confirm(panel,ticket,True)
    assert fingerprint(PAM)==original
    print("ok  guest OpenSSH public key, standard PAM password and TOTP with independent backup")

    previous = fingerprint(MAIN)
    trial(panel,dict(verify_user=admin,changes=dict(deny_groups=["daemon"])))
    assert fingerprint(MAIN)!=previous
    root("systemctl","stop",panel.test_unit)
    wait_timer()
    assert fingerprint(MAIN)==previous and fingerprint(PAM)==original
    login(stack,work,admin,port)
    print("ok  guest SSH timer restored and reloaded the old configuration without the HTTPS panel")


def socket_only(active):
    """Run only the socket check on a socket-capable disposable VM."""
    guest_only()
    before= root("systemctl","show","--property=LoadState,ActiveState,Listen,DropInPaths","ssh.socket")
    assert "LoadState=loaded" in before and ("ActiveState=active" in before or "ActiveState=inactive" in before)
    restore_socket="ActiveState=active" in before
    self_config=fingerprint(MAIN)
    folder=Path("/run/systemd/system/ssh.socket.d")
    created=not folder.exists()
    path=folder/("zz-arivo-lab-"+uuid.uuid4().hex+".conf")
    assert not folder.is_symlink() and not path.exists()
    with tempfile.TemporaryDirectory(prefix="arivo-lab-socket-") as home, ExitStack() as stack:
        work=Path(home)
        admin="adm"+uuid.uuid4().hex[:8]
        prepare_account(stack,work,admin,True,secrets.token_urlsafe(27))
        if created:
            root("mkdir","--mode=0755",str(folder))
        try:
            # Keep the original port. The override admits only a loopback
            # connection in this VM, regardless of its previous listeners.
            root("systemctl","stop","ssh.service","ssh.socket")
            made_run=not Path("/run/sshd").exists()
            if made_run:
                root("mkdir","--mode=0755","/run/sshd")
            try:
                ports=[row.split()[1] for row in ssh_options() if row.startswith("port ")]
            finally:
                if made_run:
                    root("rmdir","/run/sshd")
            assert len(ports)==1
            port=int(ports[0])
            conf=work/"socket.conf"
            conf.write_text(f"[Socket]\nListenStream=\nListenStream=127.0.0.1:{port}\n")
            root("install","-m","0644",str(conf),str(path))
            root("systemctl","daemon-reload")
            allowed=root("systemctl","show","--property=Listen","--value","ssh.socket")
            assert allowed==f"127.0.0.1:{port} (Stream)", "The override did not limit SSH to loopback"
            root("systemctl","start","ssh.socket")
            key=root("cat","/etc/ssh/ssh_host_ed25519_key.pub")
            (work/"known").write_text(f"127.0.0.1 {key}\n[127.0.0.1]:{port} {key}\n")
            with ExitStack() as sessions:
                login(sessions,work,admin,port)
                with https_panel() as panel:
                    view=status(panel)
                    assert view["editable"] and view["settings"]["port"]==port, view["reason"]
                    assert view["socket"] and not view["port_editable"] and "ssh.socket" in view["port_reason"]
                    panel.node("ssh-config-plan", {"verify_user":admin,"changes":{"port":2244 if port!=2244 else 2245}},400)
                    plan=panel.node("ssh-config-plan", {"verify_user":admin,"changes":{"managed_keys":True}})
                    assert plan["changes"] and len(plan["plan"])==64 and fingerprint(MAIN)==self_config
        finally:
            root("systemctl","stop","ssh.service","ssh.socket")
            if path.exists():
                root("unlink",str(path))
            if created:
                root("rmdir",str(folder))
            root("systemctl","daemon-reload")
            if restore_socket:
                root("systemctl","start","ssh.socket")
            if active:
                root("systemctl","start","ssh.service")
            assert before==root("systemctl","show","--property=LoadState,ActiveState,Listen,DropInPaths","ssh.socket")
            assert active==(subprocess.run(["systemctl","is-active","--quiet","ssh.service"]).returncode==0)
    print("ok  custom ssh.socket constrained to guest loopback and restored, port change refused")


def bootstrap_only(work, port):
    """Opt-in, fresh single-administrator VM. Never overwrite an existing key."""
    guest_only()
    assert os.environ.get("ARIVO_LAB_SSH_ROOT_ONLY") == "1"
    assert root("id", "-u", "root") == "0"
    assert not any(row.split()[0] in ("default", "0.0.0.0/0")
                   for row in root("ip", "route").splitlines())
    assert all(row.split(":")[0].strip() == "lo"
               for row in Path("/proc/net/dev").read_text().splitlines()[2:])
    config = ssh_options()
    assert "authenticationmethods any" in config
    assert any(line in ("permitrootlogin prohibit-password", "permitrootlogin without-password")
               for line in config), "Use a clean guest with key-only root login"
    paths = next(line.split()[1:] for line in config if line.startswith("authorizedkeysfile "))
    assert paths and all(s in (".ssh/authorized_keys", ".ssh/authorized_keys2") for s in paths)
    ssh_public(work, "root")
    pam = fingerprint(PAM)

    def present(path):
        return subprocess.run(["sudo", "-n", "test", "-e", path],
                              capture_output=True, timeout=5).returncode == 0

    # Create files exclusively by linking a new regular file, then remove
    # the staging name. A racing or pre-existing target is never replaced.
    def new_file(cleanup, source, target):
        root("test", "!", "-L", str(target))
        assert not present(target)
        staged = root("mktemp", str(target.parent / ".arivo-guest.XXXXXXXX"))
        try:
            root("install", "-m", "0600", "--", str(source), staged)
            expected = fingerprint(staged)
            root("ln", "-T", "--", staged, str(target))
        finally:
            root("unlink", staged)
        def remove():
            root("test", "!", "-L", str(target))
            assert fingerprint(str(target)) == expected
            root("unlink", str(target))
        cleanup.callback(remove)

    with ExitStack() as cleanup:
        folder = Path("/root/.ssh")
        root("test", "!", "-L", str(folder))
        if not present(folder):
            root("mkdir", "-m", "0700", "--", str(folder))
            cleanup.callback(root, "rmdir", str(folder))
        assert root("stat", "-c", "%u:%g:%a", str(folder)) == "0:0:700"
        for key in ["authorized_keys", "authorized_keys2"]:
            root("test", "!", "-L", str(folder / key))
            root("test", "!", "-s", str(folder / key))
        target = next((Path("/root")/p for p in paths if not present(Path("/root")/p)), None)
        assert target is not None, "A fresh guest with an unused default key file is required"
        root("test", "!", "-e", "/etc/ssh/arivo-keys")
        new_file(cleanup, work/"root.pub", target)
        if os.environ.get("ARIVO_LAB_SSH_PORT_CASE"):
            from lab_ssh_ports import check_port_change
            return check_port_change(work, target, port, cleanup)
        rule = work/"global"
        rule.write_text("AuthenticationMethods publickey\n")
        new_file(cleanup, rule, Path("/etc/ssh/sshd_config.d/00-arivo-guest.conf"))
        root("/usr/sbin/sshd", "-t")
        assert "authenticationmethods publickey" in ssh_options()
        root("systemctl", "reload", "ssh.service")
        with https_panel() as panel:
            args = dict(verify_user="root", changes=dict(managed_keys=True))
            initial=status(panel)
            assert initial.get("can_draft") and not initial["editable"], initial.get("reason")
            print("ok  SSH form before opening a key session",flush=True)
            panel.node("ssh-config-plan", args, 400)
            login(cleanup, work, "root", port)
            view = wait_status(panel, lambda v:v.get("editable") and v.get("root_admin"))
            assert view["editable"] and view["root_admin"] and view["settings"]["key_only"]
            if os.environ.get("ARIVO_LAB_SSH_AUTH_EXPIRY")=="1":
                before = fingerprint(MAIN)
                panel.node("ssh-config-plan", dict(verify_user="root", changes={"password":True}),400)
                started = time.monotonic()
                trial(panel, dict(verify_user="root", changes=dict(password=True,key_only=False)))
                tested = ssh_options()
                assert "passwordauthentication yes" in tested
                assert "authenticationmethods any" in tested
                assert "permitrootlogin yes" not in tested
                assert before != fingerprint(MAIN)
                root("systemctl", "stop", panel.test_unit, "arivo.service")
                print("ok  trial active, panels stopped, waiting for systemd",flush=True)
                wait_timer()
                assert time.monotonic()-started >= 179
                assert before == fingerprint(MAIN) and pam == fingerprint(PAM)
                assert fingerprint(str(target)) == fingerprint(work/"root.pub")
                assert "authenticationmethods publickey" in ssh_options()
                outcome=json.loads(root("cat","/var/lib/arivo-executor/ssh-config-outcome.json"))
                assert outcome["state"]=="expired" and outcome["service"]=="active"
                login(cleanup,work,"root",port)
                print("ok  key-only policy restored without either panel, root still works",flush=True)
                return
            panel.node("ssh-config-plan", dict(verify_user="root",changes={"deny_users":["root"]}),400)
            panel.node("ssh-config-plan", dict(verify_user="root",changes={"root":"no"}),400)
            for other in [{"port": port}, {"password": False}, {"root":"no"}]:
                panel.node("ssh-config-plan", args | {"changes":args["changes"] | other}, 400)
            version = root("dpkg-query", "-W", "-f=${Version}", "openssh-server")
            if ":8.9" in version or ":9.0" in version:
                assert not view["timed_keys"] and not view["prepare_root"]
                panel.node("ssh-config-plan", args, 400)
            else:
                assert view["timed_keys"] and view["prepare_root"]
                ticket = trial(panel, args)
                login(cleanup, work, "root", port)
                done = confirm(panel, ticket)
                assert done["settings"] == view["settings"] | {"managed_keys":True}
                assert not done["prepare_root"] and done["editable"] and fingerprint(PAM) == pam
                assert done["root_admin"] and done["can_draft"]
            # Use a throwaway local account for a separate, reversible trial.
            test_user = "mfa" + uuid.uuid4().hex[:8]
            assert not (Path("/home") / test_user).exists()
            root("useradd", "-m", "-s", "/bin/bash", test_user)
            cleanup.callback(cleanup_user, test_user)
            previous = fingerprint(MAIN)
            trial_id = trial(panel, dict(verify_user="root", changes={"deny_users": [test_user]}))
            assert status(panel)["settings"]["deny_users"] == [test_user]
            undone = mutate(panel, "ssh-config-revert", ticket=trial_id)
            assert not undone["pending"] and fingerprint(MAIN) == previous
            assert fingerprint(PAM) == pam and fingerprint(str(target)) == fingerprint(work/"root.pub")
            print("ok  verified root trial, self-lockout rejected, explicit revert restored the previous policy", flush=True)

            if not view["timed_keys"]:
                ticket = trial(panel, dict(verify_user="root", changes={"deny_users": [test_user]}))
                login(cleanup, work, "root", port)
                done = confirm(panel, ticket)
                assert done["settings"]["deny_users"] == [test_user]
                print("ok  verified root change without UTC-expiring key issuance", flush=True)
                return

            name = "first" + uuid.uuid4().hex[:8]
            group = name + "group"
            def linux(action, kind, **kw):
                req = dict(action=action, name=kind, **kw)
                plan = panel.node("linux-account-plan", req)
                if plan["operation"] == "linux-account-delete" or plan.get("previous_gid"):
                    req["confirm_name"] = kind
                assert mutate(panel, plan["operation"], **req, confirm=True,
                              prepared=plan["prepared"], plan=plan["plan"])["applied"]
                return plan["number"]

            old = linux("group-create", group)
            linux("group-delete", group)
            assert linux("group-create", group) > old
            uid = linux("user-create", name, group=group, login=True)
            key = ssh_public(work, name)
            def key_change(**params):
                req = dict(user=name, recovery="root", **params)
                plan = panel.node("ssh-key-plan", req)
                result = mutate(panel, "ssh-key-apply", **req, confirm=True, verified_access=True,
                                prepared=plan["prepared"], plan=plan["plan"])
                assert result["applied"] and result["uid"] == uid
                return result["id"]

            issued = key_change(action="grant", name="First guest key", key=key,
                                expires=int(time.time())+3600, sources=["127.0.0.1"])
            state = panel.node("ssh-admin-access", {"user":name})
            assert state["terminal"] == {"managed":True,"password":False}
            alerts = panel.send("panel/ssh-alerts", {"node":"local"})
            settings = dict(enabled=True, all_logins=True, new_ip=False, root=False, failures=False,
                            expiry=False, external=False)
            panel.send("panel/ssh-alerts-save", dict(node="local", confirm=True,
                       revision=alerts["revision"], settings=settings))
            assert panel.send("panel/inbox", {"summary":True})["poll_after_seconds"] == 5
            def includes_login(text):
                args = text.get("args", {})
                if text.get("key") == "server.ssh_watch.success_named":
                    return args.get("user") == name and args.get("ip") == "127.0.0.1"
                return any(includes_login(value) for value in args.values() if isinstance(value, dict))

            started = time.monotonic()
            with ExitStack() as user_session:
                login(user_session, work, name, port)
                while time.monotonic()-started < 25:
                    events = [e for e in panel.send("panel/inbox")["items"]
                              if e.get("destination")=="ssh-users" and includes_login(e.get("presentation") or {})]
                    if events:
                        break
                    time.sleep(.5)
                assert len(events)==1 and "127.0.0.1" in events[0]["title"] and name in events[0]["title"], "Expected one local SSH notice"
                print("ok  SSH login appeared in the real inbox in",round(time.monotonic()-started,1),"s")
            key_change(action="revoke", id=issued)
            assert not panel.node("ssh-admin-access", {"user":name})["keys"]
            assert fingerprint(str(target)) == fingerprint(work/"root.pub")
            print("ok  first source with two root-key logins, new group GID, first user key and revocation")


def login_methods_only(work,admin,port):
    """The password is synthetic and used only by the disposable guest's SSH client."""
    guest_only()
    assert os.environ.get("ARIVO_LAB_SSH_METHODS")=="1"
    assert all(row.split(":")[0].strip()=="lo" for row in Path("/proc/net/dev").read_text().splitlines()[2:])
    pam = fingerprint(PAM)
    keys = "/home/" + admin + "/.ssh/authorized_keys"
    original_key = fingerprint(keys)
    fixture=work/"key-only"
    fixture.write_text("AuthenticationMethods publickey\nPasswordAuthentication no\n" + root("cat",MAIN) + "\n")
    root("install","-m","0600",str(fixture),MAIN)
    root("/usr/sbin/sshd","-t")
    root("systemctl","reload","ssh.service")
    with ExitStack() as sessions, https_panel() as panel:
        login(sessions,work,admin,port)
        current=wait_status(panel,lambda v:v.get("editable"))
        assert current["auth_controls"] and current["settings"]["key_only"]
        def request(**changes):
            return dict(verify_user=admin,changes=changes)

        def save(changes,via_password):
            ticket=trial(panel,request(**changes))
            login(sessions,work,admin,port,password_only=via_password)
            current=confirm(panel,ticket)
            assert all(current["settings"][k]==v for k,v in changes.items())
            assert fingerprint(PAM)==pam and fingerprint(keys)==original_key
            assert (work/"password").read_text() not in json.dumps(current)
            print("ok  SSH method confirmed", sorted(changes.items()),"password proof",via_password,flush=True)
            return current

        panel.node("ssh-config-plan",request(password=True),400)
        panel.node("ssh-config-plan",request(publickey=False),400)
        current=save(dict(password=True,key_only=False),False)
        assert current["settings"]["publickey"]
        assert current["settings"]["root"] in ("prohibit-password","no")
        panel.node("ssh-config-plan",request(publickey=False),400)
        login(sessions,work,admin,port,password_only=True)
        wait_status(panel,lambda v:any(u["name"]==admin and u["password_verified"] for u in v["users"]))
        current=save(dict(publickey=False),True)
        assert current["settings"]["password"] and not current["root_admin"]
        assert "pubkeyauthentication no" in ssh_options()
        panel.node("ssh-config-plan",request(password=False),400)
        current=save(dict(publickey=True),True)
        login(sessions,work,admin,port)
        current=save(dict(password=False),False)
        assert current["settings"]["publickey"] and not current["settings"]["password"]
        assert (work/"password").read_text() not in json.dumps(panel.node("events"))
    print("ok  SSH key-only to password, password-only, keys restored and password disabled",flush=True)


def main():
    guest_only()
    active = subprocess.run(["systemctl","is-active","--quiet","ssh.service"]).returncode == 0
    if os.environ.get("ARIVO_LAB_SOCKET")=="1":
        return socket_only(active)
    stopped=os.environ.get("ARIVO_LAB_SSH_STOPPED")=="1"
    socket_active=subprocess.run(["systemctl","is-active","--quiet","ssh.socket"]).returncode==0
    before_recovery = Path("/etc/systemd/system/"+UNIT).exists()
    assert not before_recovery, "Use a clean VM without a previous SSH recovery unit"
    root("systemctl","start","ssh.service")
    root("/usr/sbin/sshd","-t")
    ports=[row.split()[1] for row in ssh_options() if row.startswith("port ")]
    assert len(ports)==1
    port=int(ports[0])
    admin,user="adm"+uuid.uuid4().hex[:8],"mfa"+uuid.uuid4().hex[:8]
    with tempfile.TemporaryDirectory(prefix="arivo-guest-ssh-") as directory, ExitStack() as stack:
        work=Path(directory)
        password=secrets.token_urlsafe(27)
        (work/"password").write_text(password)
        (work/"password").chmod(0o600)
        (work/"prompt").write_text(ASKPASS)
        (work/"prompt").chmod(0o700)
        key=root("cat","/etc/ssh/ssh_host_ed25519_key.pub")
        (work/"known").write_text(f"127.0.0.1 {key}\n[127.0.0.1]:{port} {key}\n")
        for file in (MAIN,PAM):
            root("cp","-p","--",file,str(work/Path(file).name))
        try:
            if os.environ.get("ARIVO_LAB_SSH_ROOT_ONLY")=="1":
                assert not stopped
                return bootstrap_only(work,port)
            prepare_account(stack,work,admin,True,password)
            if os.environ.get("ARIVO_LAB_SSH_METHODS")=="1":
                assert not stopped
                return login_methods_only(work,admin,port)
            prepare_account(stack,work,user,False,password)
            sessions=stack.enter_context(ExitStack())
            login(sessions,work,admin,port)
            login(sessions,work,user,port)
            with https_panel() as panel:
                exercise(panel,work,sessions,admin,user,port)
        finally:
            # The stopped-daemon regression must exercise systemd alone.
            if not stopped:
                root("arivo","ssh-config-recover","--boot")
            for file in (MAIN,PAM):
                root("cp","-p","--",str(work/Path(file).name),file)
            root("/usr/sbin/sshd","-t")
            if stopped:
                if socket_active:
                    root("systemctl","start","ssh.socket")
                if active:
                    root("systemctl","start","ssh.service")
            else:
                root("systemctl","reload","ssh.service")
            if Path("/etc/systemd/system/"+UNIT).exists():
                root("systemctl","disable",UNIT)
                root("unlink","/etc/systemd/system/"+UNIT)
                root("systemctl","daemon-reload")
            if not active:
                root("systemctl","stop","ssh.service")
    print("ok  disposable VM SSH/PAM fixture restored")


if __name__=="__main__":
    main()
