"""Disposable, NIC-free Arivo guest. All routes, accounts and certificates end with this VM."""
import os
import shutil
import socket
import ssl
import sys
import time
import json
import uuid
import subprocess
import tempfile
from pathlib import Path
from http.client import HTTPSConnection
from contextlib import closing

HERE = Path(__file__).resolve().parent
STAGE = 'preflight'
def require_isolated():
    if (not __debug__ or os.environ.get('ARIVO_LAB_VM') != 'yes' or os.getuid() == 0
            or os.geteuid() == 0 or not (HERE / 'lab_dashboard_domain.cjs').is_file()
            or not socket.gethostname().startswith('arivo-lab-')
            or os.environ.get('SSH_CONNECTION') or os.environ.get('SSH_TTY')
            or os.uname().machine != 'x86_64'):
        raise SystemExit('A fresh disposable arivo-lab Ubuntu amd64 guest and runner are required')
    assert subprocess.check_output(['id', '-un'], text=True).strip() == 'runner'
    assert subprocess.check_output(['systemd-detect-virt', '--vm'], text=True).strip() in {'kvm','qemu'}
    assert {e.name for e in Path('/sys/class/net').iterdir()} == {'lo'}
    for family in ['-4','-6']:
        assert not subprocess.check_output(['ip',family,'route','show','default']).strip()
    assert Path('/run/arivo-executor.sock').is_socket()
    for port in (80,443,18080):
        assert not subprocess.check_output(['ss','-H','-ltn','sport','=',':'+str(port)]).strip()

def stage(msg):
    global STAGE
    STAGE = msg
    print('dashboard lab:', msg, flush=True)

class LocalTLS(HTTPSConnection):
    def connect(self):
        raw = socket.create_connection(('127.0.0.1',443),timeout=10)
        try:
            self.sock = self._context.wrap_socket(raw,server_hostname=self.host)
            self.sock.settimeout(self.timeout)
        except BaseException:
            raw.close()
            raise

def main():
    require_isolated()
    sys.path.insert(0, str(HERE))
    from http_smoke import Panel
    from lab_services import require_guest, root, mutate
    from lab_proxy_wire import eventually, PANEL, SITE
    from lab_deploy import place
    from lab_route_guard import info, free
    from lab_route_editor import draft, save, toggle
    from lab_route_start import exercise_start
    require_guest()
    assert PANEL == 'panel.proxy.test' and SITE == 'app.proxy.test'
    node = shutil.which('node')
    certutil = shutil.which('certutil')
    assert node and certutil
    alias = 'dashboard.proxy.test'
    local = Panel('http://127.0.0.1:8731')
    assert not local.send('auth/status')['registered']
    stage('temporary local owner')
    password, secret = local.enroll(root('arivo','setup-code'))
    owner = {'name':'owner','password':password,'secret':secret,'otp_step':int(time.time()//30)-1}
    proxy = local.node('proxy')
    assert proxy['engine'] == 'traefik' and not proxy['running']
    stage('one native loopback application and verified Traefik release')
    name = 'labweb' + uuid.uuid4().hex[:6]
    source = name+'.py'
    root('test','!','-e','/srv/arivo/sources/'+source)
    place(source, (HERE/'lab_proxy_service.py').read_text())
    try:
        app = mutate(local,'deploy',config={
            'project':name,'instance':'web','method':'systemd','source':source,
            'port':free(socket.SOCK_STREAM),'health':'/ready','env':{'LABEL':'v1'},
            'version':'v1','domains':[SITE],'publish':18080,
        })
    finally:
        root('unlink','/srv/arivo/sources/'+source)
    assert app['runtime']['running']
    stage('read and pin the guest CA')
    pem = eventually(lambda:local.node('proxy-ca')['pem'], 35)
    assert 'PRIVATE' not in pem and pem.count('BEGIN CERTIFICATE') == 1
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    tls.load_verify_locations(cadata=pem)
    def request(host, path, expected=200, data=None, token=None):
        assert host in {alias,PANEL,SITE}
        h={'Host':host}
        if token:
            h['Authorization']='Bearer '+token
        if data is not None:
            h.update({'X-Arivo':'1','Origin':'https://'+host,'Content-Type':'application/json'})
        with closing(LocalTLS(host,443,context=tls, timeout=40)) as conn:
            conn.request('GET' if data is None else 'POST',path,
                body=None if data is None else json.dumps(data),headers=h)
            response=conn.getresponse()
            assert response.status == expected, (host,path,response.status)
            return response.headers,response.read()
    def site():
        assert json.loads(request(SITE,'/ready')[1])['version']=='v1'
    def primary():
        assert b'/app.js' in request(PANEL,'/')[1]
    eventually(site, 30)
    stage('stage and confirm the primary panel domain')
    staged = local.send('panel/access-stage',{'domain':PANEL})
    assert not staged['external'] and staged['domain'] == PANEL
    eventually(primary, 35)
    auth = json.loads(request(PANEL,'/api/v1/auth/handoff',data={'code':staged['code']})[1])
    request(PANEL,'/api/v1/panel/access-confirm',data={},token=auth['token'])
    del auth, staged
    access = local.send('panel/access')
    assert access['domain'] == PANEL and access['mode']=='domain' and not access['pending']
    stage('enable the local dashboard and confirm the binding through the route editor')
    if not local.node('proxy')['dashboard']:
        toggle(local,True)
    check = info(local)
    assert check['dashboard'] and check['panel_domain']==PANEL and check['can_dashboard']
    route = save(local,draft('',0,'',host=alias,kind='dashboard',priority=0))
    assert str(uuid.UUID(route)) == route
    (saved,) = [row for row in info(local)['rules'] if row['id']==route]
    assert saved['reachable']
    def landing():
        headers,_=request(alias,'/ignored?discard=test',expected=302)
        assert headers['Location']=='https://'+PANEL+'/#traefik-dashboard/local/'+route
    eventually(landing, 30)
    request(alias,'/api/v1/auth/status',404,{})
    request(alias,'/traefik-view',403,{})
    request(alias,'/traefik-read',403,{})
    request(alias,'/traefik-frame',403)
    site()
    primary()
    stage('isolated Chromium NSS profile and browser test')
    with tempfile.TemporaryDirectory(prefix='arivo-guest-chromium-') as fresh:
        home=Path(fresh)
        env=dict(os.environ, HOME=fresh,
                 XDG_DATA_HOME=str(home/'.local/share'), XDG_CONFIG_HOME=str(home/'.config'),
                 XDG_CACHE_HOME=str(home/'.cache'), NO_PROXY='*', no_proxy='*')
        db=home/'.local/share/pki/nssdb'
        db.mkdir(parents=True)
        ca=home/'guest-ca.pem'
        ca.write_text(pem)
        for args in [['-N','--empty-password'],['-A','-n','Arivo guest','-t','C,,','-i',str(ca)]]:
            subprocess.run([certutil,'-d','sql:'+str(db),*args],check=True,
                           timeout=12,env=env,capture_output=True)
        details = {'owner':owner,'origin':'https://'+PANEL,'alias':'https://'+alias,
                   'site':'https://'+SITE,'id':route,
                   'resolver':','.join('MAP '+host+' 127.0.0.1' for host in (PANEL,alias,SITE))}
        # No web session credential travels from Python to Node. These ephemeral
        # test-only login details go over a pipe, never command arguments or logs.
        subprocess.run([node,str(HERE/'lab_dashboard_domain.cjs')],input=json.dumps(details),
                       check=True,timeout=535,text=True,env=env)
    stage('stopped Traefik, failed publication, recovery and reviewed activation')
    exercise_start(local, route, disable=True)
    eventually(site, 30)
    eventually(primary, 30)
    stage('completed')
if __name__ == '__main__':
    try:
        main()
    except Exception as failure:
        import traceback
        frames=traceback.extract_tb(failure.__traceback__)
        rows=[Path(frame.filename).name+'#'+str(frame.lineno) for frame in frames[-5:]]
        print('dashboard failed:',STAGE,type(failure).__name__,','.join(rows),flush=True)
        if isinstance(failure,AssertionError) and len(failure.args)==1 and isinstance(failure.args[0],tuple):
            status=failure.args[0]
            if len(status)>=3 and isinstance(status[1],int) and isinstance(status[2],int):
                print('dashboard HTTP',status[1], 'expected',status[2],flush=True)
        raise SystemExit(1) from None
