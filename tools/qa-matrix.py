#!/usr/bin/env python3
"""Independent, repeatable regression runner. Never writes to a checkout image.
Each group uses a temporary copy of a specific git revision. Large tests
and user-mode tools require host tools from the matching docs. Run groups
separately for timing measurements. No package installation or uploads.
For offline Linux tests, export SBASE_TAR as an absolute local path.
"""
import argparse, csv, hashlib, os, pathlib, signal, subprocess, tempfile, time
from datetime import datetime, timezone

ROOT = pathlib.Path(__file__).resolve().parents[1]
GROUPS = {
    'base': 'live boot loader memory storage-delay fs large',
    'jobs': 'apps tasks shell filters stage10 accept10 readiness wait-tty',
    'storage': 'file-jobs picker picker-lease picker-pin picker-recovery save-picker recovery recovery-terminal recovery-large',
    'windows': 'desktop-baseline desktop session response latency workspaces workspace-state smp',
    'media': 'sound media media-gui',
    'linux': 'linux linux-exec linux-context linux-resources',
    'devices': 'usb-live usb-controllers install',
    'network': 'link sockets platform fetch-interrupt network tls tls-public tls-stream',
    'reader': 'reader-model url12 png12 raster12 raster12-gui browser-grants browser-rights browser https-session window-download browser-https',
}
SPECIAL = {
    'tls-public':['./tools/test-tls.sh','--public'],
    'tls-stream':['./tools/test-tls.sh','--stream'],
    'raster12':['python3','tools/test-raster12.py','--built'],
    'url12':['/bin/sh','-ec','cc -O2 tools/test-url12.c -o target/test-url12 && target/test-url12'],
    'png12':['/bin/sh','-ec','cc -std=c11 -O2 tools/test-png12.c -o target/test-png12 && target/test-png12'],
}
def commands(root, tests):
    yield 'build',['./tools/build-image.sh']
    for name in tests:
        if name in SPECIAL:
            yield name,SPECIAL[name]
            continue
        path = 'tools/test-'+name
        if (root/(path+'.sh')).exists():
            args = ['./'+path+'.sh']
            if '--built' in (root/(path+'.sh')).read_text() and name not in ('usb-live','usb-controllers','usb-input'):
                args.append('--built')
        else:
            args=['python3',path+'.py']
        yield name, args

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('group',choices=list(GROUPS)+['all'])
    parser.add_argument('--revision',default='HEAD')
    parser.add_argument('--only',nargs='+',choices=' '.join(GROUPS.values()).split())
    parser.add_argument('--timeout',type=int,default=2400)
    args=parser.parse_args()
    if args.only and args.group != 'all' and not set(args.only) <= set(GROUPS[args.group].split()):
        parser.error('test does not belong to selected group')
    if args.timeout < 1:
        parser.error('positive timeout required')
    rev=subprocess.check_output(['git','rev-parse','--verify','--end-of-options',args.revision+'^{commit}'],cwd=ROOT,text=True).strip()
    (ROOT/'target').mkdir(exist_ok=True)
    evidence=pathlib.Path(tempfile.mkdtemp(prefix='matrix-'+rev[:8]+'-',dir=ROOT/'target'))
    print('Evidence:',evidence,flush=True)
    failed=[]
    env=dict(os.environ,CARGO_NET_OFFLINE='true',RUSTOS_CPUS='1',PYTHONDONTWRITEBYTECODE='1')
    for key in ('RUSTOS_TLS_TEST_CA','RUSTOS_MEMORY_TEST','RUSTOS_SDK_OUT','RUSTOS_RELEASE','RUSTOS_LAB_VOLUME','CARGO_TARGET_DIR','USB_LOGS','PYTHONOPTIMIZE'):
        env.pop(key,None)
    with (evidence/'results.tsv').open('w',newline='') as f:
        rows=csv.writer(f,delimiter='\t',lineterminator='\n')
        rows.writerow(['utc','revision','group','test','seconds','status','code','sha256','command'])
        for group in (GROUPS if args.group=='all' else [args.group]):
            tests=[n for n in GROUPS[group].split() if not args.only or n in args.only]
            if not tests: continue
            with tempfile.TemporaryDirectory(prefix='rustos-qa-') as name:
                d=pathlib.Path(name)
                subprocess.run(['git','clone','--quiet','--no-checkout','--no-hardlinks',str(ROOT),'.'],cwd=d,check=True)
                subprocess.run(['git','checkout','-q','--detach',rev],cwd=d,check=True)
                for test,cmd in commands(d,tests):
                    start=time.monotonic()
                    stamp=datetime.now(timezone.utc).isoformat(timespec='seconds')
                    log=evidence/(group+'-'+test+'.log')
                    with log.open('wb') as out:
                        p=subprocess.Popen(cmd,cwd=d,env=env,stdout=out,stderr=subprocess.STDOUT,start_new_session=True,stdin=subprocess.DEVNULL)
                        try:
                            code=p.wait(timeout=args.timeout)
                            status='PASS' if code==0 else 'FAIL'
                        except subprocess.TimeoutExpired:
                            status='TIMEOUT'
                            os.killpg(p.pid,signal.SIGTERM)
                            try: code=p.wait(timeout=10)
                            except subprocess.TimeoutExpired:
                                os.killpg(p.pid,signal.SIGKILL); code=p.wait()
                    elapsed=round(time.monotonic()-start,2)
                    rows.writerow([stamp,rev,group,test,elapsed,status,code,hashlib.sha256(log.read_bytes()).hexdigest(),' '.join(cmd)])
                    f.flush()
                    print(stamp,group,test,status,elapsed,flush=True)
                    if status!='PASS':
                        failed.append((group,test))
                        if test=='build': break
    if failed: raise SystemExit('Failed: '+repr(failed))
if __name__=='__main__': main()
