"""upgrade.py DIR PKG...: checks packages, takes out needless .to_owned() where the compiler says so, prints the rest."""
import re,sys,os,subprocess,collections
d=sys.argv[1]
env=dict(os.environ,BLOOD_TOOLCHAIN='local')
for p in sys.argv[2:]:
    done=0
    for turn in range(8):
        o=subprocess.run([os.environ.get('BLOOD','blood'),'check',p,'--all-errors'],cwd=d,env=env,capture_output=True,text=True); o=o.stdout+o.stderr
        spots=set(); rest=[]
        for l in o.split('\n'):
            m=re.search(r'rejected (\w+): (.*) at (\S+?):(\d+):(\d+)',l)
            if not m:
                if re.match(r'(error|refused|\S*:? ?rejected|\[)',l) and 'definition(s) refused' not in l: rest.append(l[:260])
                continue
            if 'no method `.to_owned` on `' in m[2]: spots.add((m[3],int(m[4]),int(m[5])))
            else: rest.append(l[:300])
        if not spots: break
        for f,n,c in sorted(spots,reverse=True):
            L=open(f'{d}/{f}').read().split('\n'); s=L[n-1]; b=s.encode()
            i=b.find(b'.to_owned()',max(0,c-1-1))
            if i<0 or i>c+60: i=b.find(b'.to_owned()',max(0,c-40))
            if i<0: rest.append(f'? {f}:{n}:{c}'); continue
            L[n-1]=(b[:i]+b[i+11:]).decode(); open(f'{d}/{f}','w').write('\n'.join(L)); done+=1
    print('==',p,'fixed',done,'|',o.strip().split('\n')[-1][:120]); 
    for r in rest[:150]: print('  ',r)
