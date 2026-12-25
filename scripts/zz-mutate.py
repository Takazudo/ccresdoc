import re
p='src-tauri/src/main.rs'; s=open(p).read(); n=0
# one KILL only: signal on the first pass, then just wait
for fn in ['fn stop_process_group_at_exit','fn kill_owned_process_group']:
    i=s.index(fn); j=s.index('    let start = Instant::now();\n    loop {\n        if process_group_exists(process_group_id) {',i)
    k=s.index('        if process_group_exists(process_group_id) {',j)
    s=s[:j]+'    let mut sent = false;\n'+s[j:k]+'        if !std::mem::replace(&mut sent, true) && process_group_exists(process_group_id) {'+s[k+len('        if process_group_exists(process_group_id) {'):]
    n+=1
open(p,'w').write(s); print('mutated',n)
