"""Signed offline repository. APT reads only the test sources, lists and dpkg database.
No installation, external network traffic or global package cache updates.
"""
from pathlib import Path
import tempfile,subprocess,os,json
if os.geteuid()==0:
    raise SystemExit('Run this temporary APT fixture as an unprivileged user')
source=Path('packaging/packages.py').resolve()
with tempfile.TemporaryDirectory(prefix="arivo-apt-ui-") as work:
    base=Path(work)
    for n in ('updates','keys','lists/partial','cache/archives/partial','log','repo','empty','deb/DEBIAN'):
        (base/n).mkdir(parents=True)
    env={'PATH':'/usr/bin:/bin','HOME':work,'GNUPGHOME':work+'/keys','LC_ALL':'C.UTF-8'}
    os.chmod(base/'keys',0o700)
    os.chmod(base/'deb/DEBIAN',0o755)
    os.chmod(base/'deb',0o755)
    def run(*args,wd=base,ok=True):
        p=subprocess.run(args,cwd=wd,capture_output=True,env=env,timeout=40)
        if ok and p.returncode:raise RuntimeError(p.stderr[:420])
        return p
    try:
        run('gpg','--batch','--pinentry-mode','loopback','--passphrase','','--quick-generate-key','Arivo fixture <qa@example.invalid>','ed25519','sign','0')
        (base/'test.gpg').write_bytes(run('gpg','--batch','--export').stdout)
        app='Package: arivo-example\nVersion: {}\nArchitecture: amd64\nMaintainer: Arivo <qa@example.invalid>\nDescription: test package\n'
        (base/'status').write_text(app.format('1.0').replace('Version:', 'Status: install ok installed\nVersion:')+'\n')
        (base/'deb/DEBIAN/control').write_text(app.format('1.1'))
        run('dpkg-deb','--build','deb','repo/app.deb')
        repo=base/'repo'
        (repo/'Packages').write_bytes(run('dpkg-scanpackages','.','/dev/null',wd=repo).stdout)
        (repo/'Release').write_bytes(run('apt-ftparchive','-o','APT::FTPArchive::Release::Origin=Ubuntu','release','.',wd=repo).stdout)
        run('gpg','--batch','--yes','--clearsign','-o','InRelease','Release',wd=repo)
        (base/'sources.list').write_text('deb [signed-by='+str(base/'test.gpg')+'] file://'+str(repo)+' ./\n')
        config=''.join('Dir::'+key+' "'+str(base/value)+'";\n' for key,value in
           [('State','.'),('State::lists','lists'),('State::status','status'),('Cache','cache'),('Log','log'),
             ('Etc::parts','empty'),('Etc::main','absent'),('Etc::trustedparts','empty'),('Etc::sourcelist','sources.list'),('Etc::sourceparts','empty')])
        (base/'apt.conf').write_text(config)
        env['APT_CONFIG']=str(base/'apt.conf')
        check=run('apt-config','shell','LISTS','Dir::State::lists/d','STATUS','Dir::State::status/f','SOURCES','Dir::Etc::sourcelist/f').stdout
        assert check.count(work.encode())>=3
        cmd=['/usr/bin/apt-get','-q','-o','DPkg::Lock::Timeout=0','-o','APT::Update::Error-Mode=any','-o','Acquire::AllowInsecureRepositories=false','update']
        def listing():
            data=json.dumps(dict(mode='list',manager='apt',names=[],catalog=[],notices=[],apply=False))
            return json.loads(run('/usr/bin/python3','-I','-B',source,data).stdout)
        empty=listing()
        assert 'error' not in empty and not empty['indexed'] and not empty['updates'],str(empty)[:150]
        run(*cmd)
        fresh=listing()
        assert fresh['indexed'] and len(fresh['updates'])==1,str(fresh)[:180]
        pkg=fresh['updates'][0]
        assert pkg['name']=='arivo-example' and pkg['current']=='1.0' and pkg['version']=='1.1'
        print('ok  offline APT: missing indexes, signed refresh ->',pkg['name'],pkg['current'],'to',pkg['version'])
        (base/'sources.list').write_text('deb [signed-by='+str(base/'test.gpg')+'] file://'+str(base/'missing')+' ./\n')
        assert run(*cmd,ok=False).returncode!=0
        print('ok  unreachable source fails, test status and production APT state separate')
    finally:
        run('gpgconf','--homedir',str(base/'keys'),'--kill','gpg-agent',ok=False)
