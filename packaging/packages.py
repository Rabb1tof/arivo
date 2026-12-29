"""Embedded package-manager adapter. Only the executor can authorize a write.

Run through /usr/bin/python3 -I -B. The native resolver owns the in-memory
transaction, including dependency versions, until commit. A fresh process
must reproduce the exact reviewed set before any packages are downloaded.
"""
import contextlib
import fcntl
import glob
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit


class Refused(Exception):
    pass


def require(condition, reason):
    if not condition:
        raise Refused(reason)


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def check_locks(manager):
    paths = ("/var/lib/dpkg/lock-frontend", "/var/lib/dpkg/lock", "/var/lib/apt/lists/lock",
             "/var/cache/apt/archives/lock") if manager == "apt" else (
             "/var/lib/rpm/.rpm.lock", "/usr/lib/sysimage/rpm/.rpm.lock",
             "/run/dnf5.lock", "/run/dnf/rpmdb_lock.pid")
    for path in paths:
        try:
            with open(path, "rb") as f:
                # A non-blocking read lock conflicts with the package writer.
                # Never remove locks or signal the process holding them.
                if manager != "apt":
                    fcntl.flock(f, fcntl.LOCK_SH | fcntl.LOCK_NB)
                fcntl.lockf(f, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except FileNotFoundError:
            continue
        except BlockingIOError as exc:
            raise Refused("Пакетный менеджер занят. Дождитесь окончания системного обновления.") from exc
        except PermissionError:
            if os.getuid() == 0:
                raise Refused("Проверьте доступ исполнителя к блокировкам пакетного менеджера")
    if manager != "apt":
        for pidfile in ["/var/run/dnf.pid", "/run/dnf/rpmdb_lock.pid"]:
            if Path(pidfile).is_file():
                pid = Path(pidfile).read_text().strip()
                require(not (pid.isdigit() and pid != str(os.getpid()) and Path("/proc",pid).exists()),
                        "DNF занят другим обновлением. Повторите проверку позже.")


def row(name, arch, old, target, repo, trusted, size=0, space=0, security=False, held=False):
    key = name + ":" + arch
    require(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._+~-]{0,150}:[a-zA-Z0-9_+-]{1,34}", key),
            "Обнаружено нестандартное имя пакета. Проверьте конфигурацию менеджера пакетов.")
    kernel = name.startswith(("linux-image", "linux-headers", "linux-modules", "linux-generic",
                              "linux-virtual", "linux-aws", "linux-azure", "kernel-", "linux-gcp")) or name=="kernel"
    return dict(id=key, name=name, arch=arch, current=old or "", version=target or "",
                source=repo if re.fullmatch(r"[a-zA-Z0-9._+~/() ,:-]{0,192}", repo) else "repository",
                trusted=bool(trusted), download=int(size), space=int(space),
                security=bool(security), held=bool(held), kernel=kernel)


def units(paths):
    return {os.path.basename(p) for p in paths if
            re.fullmatch(r"/(?:usr/)?lib/systemd/system/[\w.@:-]+\.service", p)}


def details(data, changes, warnings, services, start_space=0):
    # Current unit files cover upgrades. A newly installed daemon does not
    # have a file list in dpkg yet, so also identify its well-known unit.
    daemons={"nginx":"nginx","docker.io":"docker","docker-ce":"docker","containerd":"containerd",
             "containerd.io":"containerd","ssh":"ssh","openssh-server":"sshd","logrotate":"logrotate"}
    for change in changes:
        service=daemons.get(change["name"])
        if service:
            services.add(service+".service")
    changes.sort(key=lambda r:r["id"])
    mode = data["mode"]
    requested = set(data["names"])
    if mode=="install" and any(r["name"]=="docker-compose" and not re.match(r"^(?:\d+:)?(?:[2-9]|\d{2,})\.",r["version"]) for r in changes):
        warnings.append("Нужен подключаемый модуль Docker Compose версии 2 или новее. Проверьте доступные источники пакетов.")
    if mode=="install" and any(r["current"] for r in changes):
        warnings.append("Требуется обновить уже установленные зависимости. Сначала согласуйте их в обновлениях ОС.")
    if mode != "configure" and any(not c["trusted"] for c in changes):
        warnings.append("Не подтверждена подпись источника или пакета. Проверьте репозитории на сервере.")
    if any(c["held"] for c in changes):
        warnings.append("Требуется изменение удержанного пакета. Arivo не снимает удержание.")
    for r in changes:
        r["dependency"] = mode != "configure" and r["name"] not in requested and r["id"] not in requested
    download = sum(r["download"] for r in changes)
    disk = max(0,start_space,sum(r["space"] for r in changes))
    if os.statvfs("/").f_bavail * os.statvfs("/").f_frsize < disk + download + 128*1024**2:
        warnings.append("Мало места на системном диске для пакетов и распаковки.")
    reboot = any(r["kernel"] or r["name"] in ("systemd", "libc6", "glibc", "linux-firmware", "microcode.ctl",
                                             "intel-microcode", "amd64-microcode") for r in changes)
    return dict(changes=changes, blocked=sorted(set(warnings)), download=download, space=disk,
                services=sorted(services), possible_reboot=reboot,
                transaction=digest([mode,sorted(requested),changes,sorted(services),reboot]))


def authorize(data, plan):
    if not data.get("apply"):
        return False
    require(data["mode"] != "configure" or plan["changes"], "Набор dpkg изменился. Откройте расчёт повторно.")
    require(data["mode"] != "configure" or data.get("impact") is True,
            "Подтвердите проверку пакетов и возможный перезапуск служб.")
    if data["manager"] != "apt" and not plan["changes"] and not plan["blocked"]:
        return False
    require(not plan["blocked"], "Установку блокируют замечания к плану")
    require(plan["transaction"] == data.get("transaction"), "План пакетов изменился. Повторите проверку.")
    require(data.get("confirm") is True and (not plan["possible_reboot"] or data.get("impact") is True),
            "Подтвердите изменения и возможную необходимость перезагрузки.")
    require(int(data["start"]) <= int(time.time()) < int(data["end"]),
            "Установка вне согласованного окна. Подготовьте новый план.")
    return bool(plan["changes"])


def unverified_sources():
    hosts=set()
    files=["/etc/apt/sources.list"]+glob.glob("/etc/apt/sources.list.d/*.list")+glob.glob("/etc/apt/sources.list.d/*.sources")
    for file in files:
        if not Path(file).is_file():
            continue
        src=re.sub(r"(?m)^[ \t]*#.*$", "",Path(file).read_text(errors="replace"))
        for block in (re.split(r"\n\s*\n",src) if file.endswith(".sources") else src.splitlines()):
            if re.search(r"(?i)\b(?:trusted|allow-insecure|allow-weak)\s*[:=]\s*(?:yes|true|1)\b",block):
                # The repository authority can include credentials, IPv6
                # brackets, or a port. Match only normalized host names.
                for uri in re.findall(r"\b[\w+.-]+:[/][^\s]+", block):
                    hosts.add(urlsplit(uri).hostname or "")
    return hosts


def trusted_origin(origin, version, excluded):
    # APT mirror+file stores the mirror list locally and intentionally has
    # no fixed site. Its repository still needs signed Release metadata.
    if not origin.trusted:
        return False
    if origin.site:
        site = urlsplit("//" + origin.site).hostname
        return bool(site) and site not in excluded
    return ("" not in excluded and origin.origin in ("Ubuntu","Debian")
            and version.uri.startswith("mirror+file:/"))


def distro_fixes(cache, records, compare, insecure, unfinished=()):
    # Compare complete distribution versions, including epochs and backports.
    # An upstream version or a matching package name alone is not proof.
    if not records:
        return []
    by_name={}
    for entry in records:
        by_name.setdefault((entry["name"],entry["source"]),[]).append(entry)
    result=[]
    for p in cache:
        if not p.is_installed:
            continue
        old=p.installed
        for label,actual,src in [(p.shortname,old.version,False),(old.source_name,old.source_version,True)]:
            for notice in by_name.get((label,src),[]):
                def trusted(version):
                    origins=[o for o in version.origins if o.archive!="now"]
                    return bool(origins) and all(trusted_origin(o,version,insecure)
                        and o.origin==notice["vendor"] for o in origins)
                candidate=p.candidate
                fixed=notice["fixed"]
                status="review"
                pending = unfinished and (p.shortname+":"+p.architecture() in unfinished
                                          or p.shortname+":all" in unfinished)
                if pending:
                    status="review"
                elif compare(actual,fixed)>=0 and trusted(old):
                    status="resolved"
                elif candidate and trusted(candidate) and compare(actual,fixed)<0:
                    current=candidate.source_version if src else candidate.version
                    if compare(current,fixed)>=0 and candidate.source_name==old.source_name:
                        status="vendor"
                result.append(dict(name=p.shortname,version=actual,fixed=fixed,status=status,
                                   code=notice["code"],source=notice["vendor"]))
                if len(result)>=700:
                    return result
    return result


def dpkg_records(directory):
    # dpkg, unlike the APT candidate list, distinguishes unpacking, successful
    # configuration and pending triggers. Never use human-readable dpkg output.
    output = subprocess.check_output([
        "/usr/bin/dpkg-query", "--admindir=" + str(directory), "-W",
        "-f=" + "\t".join("$" + "{" + field + "}" for field in
                         ("Package", "Architecture", "Version", "db:Status-Abbrev",
                          "Triggers-Awaited", "Triggers-Pending")) + "\n"
    ], stderr=subprocess.DEVNULL, timeout=30, text=True)
    records = {}
    for line in output.splitlines():
        name, arch, version, status, awaited, pending = line.split("\t")
        require(len(status) == 3 and status[1] in "ncHUFWti" and status[2] in " R",
                "Не удалось определить состояние dpkg. Проверьте базу пакетов.")
        if status[1] in "nc" and status[2] == " ":
            continue
        key = name + ":" + arch
        require(re.fullmatch(r"[a-z0-9][a-z0-9+.-]*:[a-z0-9][a-z0-9-]*", key) and
                key not in records and len(key) <= 187 and len(version) <= 255,
                "Не удалось проверить имя или версию пакета dpkg.")
        records[key] = dict(version=version, status=status, awaited=awaited, pending=pending)
    return records


def incomplete(records):
    return {key: p for key, p in records.items() if p["status"][1:] != "i "}


def dpkg_key(records, key, native):
    # APT can represent an Architecture:all package using the native arch.
    name, arch = key.split(":")
    if arch == native and key not in records and name + ":all" in records:
        key = name + ":all"
    return key


def package_states(records, targets, native):
    by_id = {dpkg_key(records, p["id"], native): p["version"] for p in targets or []}
    states = []
    for key in sorted(set(by_id) | set(incomplete(records))):
        record = records.get(key)
        version = record["version"] if record else ""
        status = record["status"] if record else "un "
        target = by_id.get(key, "")
        if status[2] == "R" or status[1] == "H":
            state = "broken"
        elif status[1] in "UF":
            state = "configure"
        elif status[1] in "Wt":
            state = "triggers"
        elif status[1] == "i" and version == target:
            state = "installed"
        else:
            state = "unchanged"
        states.append(dict(id=key, current=version, version=target, state=state))
    return states


def recovery_issues(cache, items):
    issues = []
    if cache.dpkg_journal_dirty or cache.broken_count:
        issues.append("Журнал dpkg не завершён или нарушены зависимости. Проверьте пакетный менеджер на сервере.")
    if len(items) > 256:
        issues.append("Слишком много незавершённых изменений. Проверьте dpkg на сервере.")
        return issues
    for p in items.values():
        status = p["status"]
        if status not in {"iU ", "iF ", "iW ", "it "} or not p["version"]:
            issues.append("Нужна ручная проверка dpkg. Есть удержание, повреждение или решение об удалении.")
            break
        if (status[1] == "t" and not p["pending"]) or (status[1] == "W" and not p["awaited"]):
            issues.append("Не удалось определить ожидающие триггеры. Проверьте dpkg на сервере.")
            break
        for owner in p["awaited"].split():
            matches = [k for k in items if owner in (k, k.split(":")[0]) and items[k]["pending"]]
            if len(matches) != 1:
                issues.append("Неизвестный обработчик триггера. Проверьте dpkg на сервере.")
                return issues
    return issues


def recovery_plan(data, cache, items, issues, records, native):
    changes, services = [], set()
    reviewed = {(dpkg_key(records, row["id"], native), row["version"])
                for row in data.get("last_plan") or []}
    for key, p in sorted(items.items())[:256]:
        name, arch = key.split(":")
        package = cache.get(name if arch == "all" else key)
        if package is None or package.installed is None or package.installed.version != p["version"]:
            issues.append("Состояние dpkg изменилось. Обновите список пакетов.")
            continue
        services.update(units(package.installed_files))
        item = row(name, arch, p["version"], p["version"], "dpkg", False,
                   held=p["status"][0] == "h")
        # Already unpacked, no candidate lookup, download or signature claim.
        item["state"] = "configure" if p["status"][1] in "UF" else "triggers"
        item["matches_plan"] = (key, p["version"]) in reviewed if reviewed else None
        item["status_digest"] = digest(p)
        changes.append(item)
    return details(data, changes, issues, services)


def preflight():
    # Check the effective sandbox, not merely the installed unit text.
    # An empty unlinked file with no execute bits cannot grant privileges.
    try:
        with tempfile.TemporaryFile(dir="/var/lib/dpkg") as file:
            os.fchmod(file.fileno(), 0o6000)
            allowed = os.fstat(file.fileno()).st_mode & 0o7777 == 0o6000
    except OSError:
        allowed = False
    require(allowed, "Проверка прав до установки. Служба APT не может выставить SUID/SGID. Проверьте ограничения systemd.")


def check_result(records, changes, native):
    issues = incomplete(records)
    if issues:
        raise Refused("Проверка dpkg · " + min(issues) + ". Есть незавершённые изменения. Проверьте состояние и план настройки.")
    for c in changes:
        found = records.get(dpkg_key(records, c["id"], native))
        require(found and found["version"] == c["version"] and found["status"][1:] == "i ",
                "Проверка dpkg · " + c["id"] + ". Версия или настройка не подтверждена. Проверьте состояние пакетов.")


def safe_failure(stage, package, reason):
    # Native diagnostics may include URLs, repository credentials and
    # output of maintainer scripts. Only report an allowlisted category.
    message = str(reason).lower()
    if "permission" in message or "operation not permitted" in message:
        detail = "Отказ в доступе. Проверьте права службы APT и файловой системы."
    elif "no space" in message:
        detail = "Недостаточно места. Проверьте свободное место и количество файлов."
    elif any(term in message for term in ("could not get lock", "unable to lock", "unable to acquire", "lock-frontend")):
        detail = "Пакетный менеджер занят. Дождитесь окончания системного обновления."
    elif "signature" in message or "hash sum" in message or "unauthenticated" in message:
        detail = "Не подтверждена подпись или контрольная сумма. Проверьте источники."
    elif stage == "Загрузка":
        detail = "Проверьте доступность и подписи репозиториев."
    else:
        detail = "dpkg не подтвердил выполнение. Проверьте состояние пакетов и план настройки."
    return Refused(stage + (" · " + package if package else "") + ". " + detail)


def apt_commit(cache, changes):
    from apt.progress.base import InstallProgress
    allowed = {c["id"] for c in changes} | {c["name"] for c in changes}

    class Progress(InstallProgress):
        stage = "Загрузка"
        package = changes[0]["id"] if len(changes) == 1 else ""
        failure = None

        def processing(self, pkg, stage):
            self.stage = {"configure": "Настройка", "trigproc": "Триггеры"}.get(stage, "Распаковка")
            self.package = pkg if pkg in allowed else ""

        def status_change(self, pkg, percent, status):
            if pkg in allowed:
                self.package = pkg
            message = status.lower()
            if "configur" in message or "setting up" in message:
                self.stage = "Настройка"
            elif "trigger" in message:
                self.stage = "Триггеры"
            elif "unpack" in message or "preparing" in message:
                self.stage = "Распаковка"
            elif self.stage == "Загрузка":
                self.stage = "Применение"

        def error(self, pkg, errormsg):
            if self.failure is None:
                stage = "Распаковка" if "unpack" in errormsg.lower() else self.stage
                self.failure = safe_failure(stage, pkg if pkg in allowed else self.package, errormsg)

    progress = Progress()
    try:
        ok = cache.commit(install_progress=progress, allow_unauthenticated=False)
    except Exception as e:
        raise progress.failure or safe_failure(progress.stage, progress.package, e) from None
    if not ok or progress.failure:
        raise progress.failure or safe_failure(progress.stage, progress.package, "")


def dpkg_step(apt_pkg, option, keys):
    if not keys:
        return
    args = [key.removesuffix(":all") for key in sorted(keys)]
    stage = "Настройка" if option == "--configure" else "Триггеры"
    package = args[0]
    allowed = set(args) | {k.split(":")[0] for k in args}
    failure = None
    # Keep the frontend lock. Only dpkg itself should acquire the inner
    # lock. Never use --pending, force-hold, or automatic trigger expansion.
    apt_pkg.pkgsystem_unlock_inner()
    try:
        with subprocess.Popen(
            ["/usr/bin/dpkg", "--no-triggers", "--force-confold", "--status-fd=1", option, *args],
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            env=dict(os.environ, DPKG_FRONTEND_LOCKED="true")
        ) as child:
            while line := child.stdout.readline(4096):
                message = line.decode(errors="replace").strip()
                if message.startswith("processing: "):
                    key = message.rsplit(": ", 1)[-1]
                    if key in allowed:
                        package = key
                elif message.startswith("status: ") and " : error : " in message and not failure:
                    failure = safe_failure(stage, package, message)
            if child.wait() or failure:
                raise failure or safe_failure(stage, package, "")
    finally:
        apt_pkg.pkgsystem_lock_inner()


def configure(apt_pkg, directory, items):
    dpkg_step(apt_pkg, "--configure", [k for k, p in items.items() if p["status"][1] in "UF"])
    # postinst can activate an additional trigger. Require a fresh review
    # before processing it, even if its owner already appeared in the plan.
    left = incomplete(dpkg_records(directory))
    for key, p in left.items():
        require(key in items and p["status"] in {"iW ", "it "} and
                p["version"] == items[key]["version"] and p["pending"] == items[key]["pending"] and
                p["awaited"] == items[key]["awaited"],
                "Состав триггеров изменился. Откройте новый план завершения настройки.")
    dpkg_step(apt_pkg, "--triggers-only", [k for k, p in left.items() if p["status"] == "it "])


def apply_apt(data, plan, directory, native, cache, operation):
    if data.get("apply") and data.get("expected"):
        # Only the privileged worker supplies a matching success receipt.
        # A retry cannot reapply an old transaction, even if a package has
        # since been downgraded or a newer candidate has appeared.
        require(data["mode"] in ("install", "upgrade") and not plan["changes"] and not plan["blocked"],
                "План уже выполнен. Проверьте версии заново.")
        check_result(dpkg_records(directory), data["expected"], native)
        plan["transaction"] = data["transaction"]
    if not authorize(data, plan):
        return plan
    preflight()
    stage = "Применение dpkg"
    try:
        operation()
        stage = "Проверка dpkg"
        check_result(dpkg_records(directory), plan["changes"], native)
        cache.open()
        require(not cache.broken_count and not cache.dpkg_journal_dirty,
                "Проверка dpkg. Проверьте зависимости и состояние пакетного менеджера.")
        plan["remaining_updates"] = sum(p.is_installed and p.is_upgradable for p in cache)
        plan["applied"] = True
        return plan
    except Exception as exc:
        # A non-zero exit can leave a mixture of configured and unpacked
        # packages. Reconcile here even if the caller has already disconnected.
        reason = exc if isinstance(exc, Refused) else safe_failure(stage, "", exc)
        try:
            records = dpkg_records(directory)
            states = package_states(records, plan["changes"], native)
            installed = sum(p["state"] == "installed" for p in states)
            note = f"Установлено из плана · {installed} из {len(plan['changes'])}. Незавершённых пакетов · {len(incomplete(records))}."
        except Exception:
            note = "Не удалось сверить dpkg. Проверьте состояние пакетов перед повтором."
        raise Refused(f"{reason} {note}") from None


def apt_operation(data):
    import apt
    import apt_pkg
    apt_pkg.init_config()
    for setting in ["Dir::Cache::pkgcache","Dir::Cache::srcpkgcache"]:
        apt_pkg.config.set(setting,"")
    apt_pkg.config.set("DPkg::Lock::Timeout","0")
    apt_pkg.config.set("Dpkg::Options::","--force-confold")
    for opt in ["APT::Get::AllowUnauthenticated","APT::Install-Recommends",
                "Acquire::AllowInsecureRepositories","Acquire::AllowDowngradeToInsecureRepositories"]:
        apt_pkg.config.set(opt,"false")
    apt_pkg.init_system()
    insecure=unverified_sources()
    lock = apt_pkg.SystemLock() if data.get("apply") else contextlib.nullcontext()
    with lock, apt.Cache(memonly=True) as cache:
        database = Path(apt_pkg.config.find_file("Dir::State::status"))
        directory = database.parent
        native = apt_pkg.config.find("APT::Architecture")
        records = dpkg_records(directory)
        unfinished = incomplete(records)
        issues = recovery_issues(cache, unfinished)
        if data.get("apply"):
            require(database == Path("/var/lib/dpkg/status"), "Проверьте каталог состояния dpkg.")
            os.environ["DEBIAN_FRONTEND"] = "noninteractive"
            os.environ["NEEDRESTART_MODE"] = "l"
        if data["mode"] == "configure":
            plan = recovery_plan(data, cache, unfinished, issues, records, native)
            return apply_apt(data, plan, directory, native, cache,
                             lambda: configure(apt_pkg, directory, unfinished))
        def held(p):
            return p._pkg.selected_state == apt_pkg.SELSTATE_HOLD
        def describe(p):
            old=p.installed
            v=p.candidate or old
            origins=[o for o in v.origins if o.archive != "now"]
            trusted=bool(origins) and v.downloadable and all(
                trusted_origin(o,v,insecure) for o in origins)
            repo=", ".join(sorted(set((o.origin or o.site)+"/"+o.archive for o in origins)))
            security=bool(getattr(v,"is_security_update",False)) or any(
                "security" in o.archive.lower() or "security" in o.label.lower() for o in origins)
            item=row(p.shortname, p.architecture(),old.version if old else "",v.version,repo,trusted,
                     v.size,v.installed_size-(old.installed_size if old else 0),security,held(p))
            if data["mode"]!="list":
                item["checksum"]=v.sha256 or ""
                item["trusted"] &= bool(re.fullmatch("[a-fA-F0-9]{64}",item["checksum"]))
            return item
        if data["mode"]=="list":
            choices=[describe(cache[n]) for n in data["catalog"] if n in cache and cache[n].candidate]
            updates=[describe(p) for p in cache if p.is_installed and (p.is_upgradable or held(p))]
            indexed=any(f.index_type=="Debian Package Index" and f.archive!="now" for f in cache._cache.file_list)
            return dict(choices=choices,updates=updates,indexed=indexed,
                        package_states=package_states(records, data.get("expected"), native),
                        recovery=dict(count=len(unfinished), blocked=issues),
                        notices=distro_fixes(cache,data.get("notices",[]),apt_pkg.version_compare,insecure,unfinished))
        if issues or unfinished:
            plan = details(data, [], issues or ["Сначала завершите настройку dpkg в системных пакетах."], set())
            authorize(data, plan)
            return plan
        pending=[]
        warnings=[]
        for name in data["names"]:
            p=cache.get(name)
            require(p is not None and p.candidate is not None,"Пакет недоступен. Проверьте источники и обновите список.")
            if data["mode"]=="install":
                if p.is_installed:
                    continue
            else:
                require(p.is_installed,"В режиме обновления можно выбрать только установленные пакеты")
                if held(p):
                    warnings.append("Удержана версия "+p.shortname)
                    continue
                if not p.is_upgradable:
                    continue
            pending.append(p)
        with cache.actiongroup():
            for p in pending:
                p.mark_install(auto_fix=False,auto_inst=True,from_user=not p.is_auto_installed)
        changes=[]
        services=set()
        if cache.broken_count:
            warnings.append("Не удалось согласовать зависимости без конфликтов.")
        for p in cache.get_changes():
            if p.marked_delete or p.marked_downgrade or p.marked_reinstall:
                warnings.append("Требуется удаление, понижение или переустановка "+p.shortname)
                continue
            changes.append(describe(p))
            services.update(units(p.installed_files))
        if any(not (p.marked_install or p.marked_upgrade) for p in pending):
            warnings.append("Не все выбранные версии могут быть установлены.")
        plan=details(data,changes,warnings,services,cache.required_space)
        return apply_apt(data, plan, directory, native, cache, lambda: apt_commit(cache, changes))


def rpm_verify(changes):
    found = subprocess.check_output(["/usr/bin/rpm","-qa","--queryformat","%{NAME}:%{ARCH} %{EPOCHNUM}:%{VERSION}-%{RELEASE}\n"],
                                    timeout=70,stderr=subprocess.DEVNULL,text=True)
    records={s.replace(" 0:"," ",1) for s in found.splitlines()}
    require(all((p["id"]+" "+p["version"]).replace(" 0:"," ",1) in records for p in changes),
            "RPM не подтвердил новые версии. Проверьте состояние пакетов.")


def held_rpms():
    locked=set()
    for path in ["/etc/dnf/plugins/versionlock.list","/etc/yum/pluginconf.d/versionlock.list",
                 "/etc/dnf/versionlock.toml"]:
        if not Path(path).exists():
            continue
        for line in Path(path).read_text(errors="replace").splitlines():
            line=line.strip().split("#")[0]
            key=re.fullmatch(r'''name\s*=\s*['"]([a-zA-Z0-9._+-]+)['"]''',line)
            if key:
                locked.add(key[1])
            elif line and path.endswith(".list"):
                name=re.split(r"-(?:[0-9]:)?[0-9*]",line.lstrip("!"),maxsplit=1)[0]
                locked.add(name)
    return locked


def rpm_request(data, installed, available, upgrades, held, describe):
    if data["mode"]=="list":
        choices=[describe(p) for key,p in available.items() if key.split(":")[0] in data["catalog"]]
        updates=[describe(p) for p in upgrades.values()]
        for key,p in installed.items():
            name,arch=key.split(":")
            if name in held and key not in upgrades:
                updates.append(row(name,arch,p[0],"","",False,held=True))
        return dict(choices=choices,updates=updates)
    wanted=[]
    for name in data["names"]:
        if data["mode"]=="install":
            if any(k.split(":")[0]==name for k in installed):
                continue
            candidates=[p for k,p in available.items() if k.split(":")[0]==name]
            require(candidates,"Пакет недоступен. Проверьте репозитории и обновите список.")
            wanted.append(candidates[0])
        else:
            require(name in installed,"Выберите установленный пакет с архитектурой.")
            if name in upgrades:
                wanted.append(upgrades[name])
    return wanted


def dnf_operation(data):
    import dnf
    import dnf.transaction as txn
    import hawkey
    with dnf.Base() as base:
        base.conf.read()
        base.conf.install_weak_deps=False
        base.conf.substitutions.update_from_etc(base.conf.installroot,base.conf.varsdir)
        base.read_all_repos()
        base.fill_sack(load_system_repo=True)
        def key(p):
            return p.name+":"+p.arch
        installed={key(p):(p.evr,p) for p in base.sack.query().installed()}
        candidates=base.sack.query().available().filter(arch=[os.uname().machine,"noarch"])
        upgrades={key(p):p for p in candidates.upgrades().latest()}
        available={key(p):p for p in candidates.filter(name=data.get("catalog",data["names"])).latest()}
        held=held_rpms()
        def describe(p):
            version,prior=installed.get(key(p),("",None))
            advisories=[a for a in prior.get_advisories(hawkey.GT) if a.type==hawkey.ADVISORY_SECURITY] if prior else []
            security=bool(advisories)
            entry=row(p.name,p.arch,version,p.evr,p.repoid,p.repo.gpgcheck,
                      p.downloadsize,p.installsize-(prior.installsize if prior else 0),
                      security,p.name in held)
            entry["notices"]=[a.id for a in advisories][:12]
            checksum=p.returnIdSum()
            entry["checksum"]=checksum[1] if checksum else ""
            return entry
        wanted=rpm_request(data,installed,available,upgrades,held,describe)
        if isinstance(wanted,dict):
            return wanted
        if not wanted:
            return details(data,[],[],set())
        for pkg in wanted:
            if data["mode"]=="install":
                base.package_install(pkg)
            else:
                base.package_upgrade(pkg)
        base.resolve(allow_erasing=False)
        warnings=[]
        if any(t.action not in (txn.PKG_INSTALL,txn.PKG_UPGRADE,txn.PKG_UPGRADED) for t in base.transaction):
            warnings.append("Транзакция DNF требует удаления или замены пакета.")
        selected=list(base.transaction.install_set)
        if not all(key(p) in {key(q) for q in selected} for p in wanted):
            warnings.append("DNF не смог подобрать все версии.")
        services=set()
        for pkg in selected:
            old=installed.get(key(pkg))
            services.update(units(old[1].files if old else pkg.files))
        plan=details(data,[describe(p) for p in selected],warnings,services)
        if authorize(data,plan):
            base.download_packages(selected)
            require(all(base.package_signature_check(p)[0]==0 for p in selected),
                    "Подпись RPM не подтверждена. Проверьте ключи источника вручную.")
            base.do_transaction()
            rpm_verify(plan["changes"])
            plan["applied"]=True
        return plan


def dnf5_operation(data):
    import libdnf5 as d
    base=d.base.Base()
    base.load_config()
    base.get_config().get_install_weak_deps_option().set(False)
    base.get_config().get_optional_metadata_types_option().add_item(d.conf.Option.Priority_RUNTIME,"updateinfo")
    base.setup()
    sack=base.get_repo_sack()
    sack.create_repos_from_system_configuration()
    sack.load_repos()
    def key(p):
        return p.get_name()+":"+p.get_arch()
    present=d.rpm.PackageQuery(base)
    present.filter_installed()
    installed={key(p):(p.get_evr(),p) for p in present}
    latest=d.rpm.PackageQuery(base)
    latest.filter_upgrades()
    latest.filter_latest_evr()
    upgrades={key(p):p for p in latest}
    candidates=d.rpm.PackageQuery(base)
    candidates.filter_available()
    candidates.filter_name(data.get("catalog",data["names"]))
    candidates.filter_arch([os.uname().machine,"noarch"])
    candidates.filter_latest_evr()
    available={key(p):p for p in candidates}
    held=held_rpms()
    security=d.advisory.AdvisoryQuery(base)
    security.filter_type(["security"])
    security.filter_packages(present,d.common.QueryCmp_GT)
    fixes={}
    for issue in security.get_advisory_packages_sorted(present,d.common.QueryCmp_GT):
        ids=fixes.setdefault(key(issue),[])
        if hasattr(issue,"get_advisory"):
            ids.append(issue.get_advisory().get_name())
    def describe(p):
        version,prior=installed.get(key(p),("",None))
        entry=row(p.get_name(),p.get_arch(),version,p.get_evr(),p.get_repo_id(),
                  p.is_pkg_gpgcheck_enabled(),p.get_download_size(),
                  p.get_install_size()-(prior.get_install_size() if prior else 0),
                  key(p) in fixes,p.get_name() in held)
        entry["notices"]=sorted(set(fixes.get(key(p),[])))[:12]
        entry["checksum"]=p.get_checksum().get_checksum()
        return entry
    wanted=rpm_request(data,installed,available,upgrades,held,describe)
    if isinstance(wanted,dict):
        return wanted
    if not wanted:
        return details(data,[],[],set())
    goal=d.base.Goal(base)
    for pkg in wanted:
        if data["mode"]=="install":
            goal.add_rpm_install(pkg)
        else:
            goal.add_rpm_upgrade(pkg)
    transaction=goal.resolve()
    require(transaction.get_problems()==0,"Проверьте конфликты зависимостей DNF5.")
    changes=[]
    warnings=[]
    services=set()
    for part in transaction.get_transaction_packages():
        action=part.get_action()
        if action==d.transaction.TransactionItemAction_REPLACED:
            continue
        if action not in (d.transaction.TransactionItemAction_INSTALL,d.transaction.TransactionItemAction_UPGRADE):
            warnings.append("Транзакция DNF5 требует удаления или замены пакета.")
            continue
        p=part.get_package()
        previous=installed.get(key(p))
        if any(key(old)!=key(p) for old in part.get_replaces()):
            warnings.append("DNF5 предлагает заменить другой пакет.")
        changes.append(describe(p))
        services.update(units(previous[1].get_files() if previous else p.get_files()))
    if not all(key(p) in {q["id"] for q in changes} for p in wanted):
        warnings.append("DNF5 не смог подобрать все версии.")
    plan=details(data,changes,warnings,services)
    if authorize(data,plan):
        transaction.download()
        require(transaction.check_gpg_signatures(),"Подпись RPM не подтверждена.")
        transaction.set_description("Arivo package maintenance")
        require(transaction.run()==d.base.Transaction.TransactionRunResult_SUCCESS,
                "Транзакция DNF5 не выполнена. Проверьте блокировки и журнал DNF.")
        rpm_verify(plan["changes"])
        plan["applied"]=True
    return plan


def dispatch(data):
    manager=data["manager"]
    check_locks(manager)
    require(data["mode"] in ("list","install","upgrade") or
            (data["mode"] == "configure" and manager == "apt" and not data["names"]),
            "Выберите операцию пакетного менеджера")
    if data["mode"]=="install":
        require(len(data["names"])==1 and data["names"][0] in data["catalog"],
                "Этого компонента нет в списке разрешённых")
    if data["mode"]=="upgrade":
        require(0<len(data["names"])<=256 and all(re.fullmatch(
            r"[a-zA-Z0-9][a-zA-Z0-9._+~-]{0,150}:[a-zA-Z0-9_+-]{1,34}", s) for s in data["names"]),
            "Выберите установленные пакеты по их идентификаторам")
    if manager=="apt":
        return apt_operation(data)
    if manager=="dnf":
        return dnf_operation(data)
    if manager=="dnf5":
        return dnf5_operation(data)
    raise Refused("Пакетный менеджер не поддерживается")


if __name__=="__main__":
    # Library and maintainer-script output is private. Keep a single structured
    # channel that cannot be confused with their stdout or diagnostic text.
    fd=os.dup(1)
    with open(os.devnull,"wb") as silent:
        os.dup2(silent.fileno(),1)
        os.dup2(silent.fileno(),2)
    try:
        request=json.loads(sys.argv[1]) if len(sys.argv) > 1 else json.load(sys.stdin)
        result=dispatch(request)
    except Refused as e:
        result={"error":str(e)}
    except ModuleNotFoundError:
        result={"error":"Установите системный модуль пакетного менеджера для Python. Для APT нужен python3-apt, для DNF — python3-dnf или python3-libdnf5."}
    except Exception:
        result={"error":"Не удалось выполнить операцию. Проверьте блокировки, доступ к репозиториям и системный журнал пакетного менеджера."}
    with os.fdopen(fd,"wb") as stream:
        stream.write(json.dumps(result,ensure_ascii=False,separators=(",",":")).encode())
