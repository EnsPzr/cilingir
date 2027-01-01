#!/usr/bin/env python3
"""Her dil dosyasında aynı anahtarlar, aynı yer tutucular ve boş olmayan metinler olmalı."""
import glob,json,os,re,sys
D=os.path.join(os.path.dirname(os.path.abspath(__file__)),'../locales'); L=lambda p: json.load(open(p,encoding='utf-8'))
en=L(D+'/en.json'); bad=0; ph=lambda s: sorted(re.findall(r'\{\w+\}',s)); files=sorted(glob.glob(D+'/*.json')); names={}
for p in files:
    c=os.path.basename(p)[:-5]
    try: d=L(p)
    except Exception as e: print(c,'JSON:',e); bad+=1; continue
    for k in en.keys()-d.keys(): print(c,'eksik',k); bad+=1
    for k in d.keys()-en.keys(): print(c,'fazla',k); bad+=1
    for k in en.keys()&d.keys():
        if not d[k].strip() or ph(d[k])!=ph(en[k]): print(c,'yer tutucu/boş',k,d[k]); bad+=1
    same=[k for k in en if c!='en' and d.get(k)==en[k] and len(en[k])>12]
    if same: print(c,'çevrilmemiş?',same); bad+=1
    if d.get('_name') in names: print(c,'aynı dil adı',names[d['_name']]); bad+=1
    names[d.get('_name')]=c
print(len(files),'dil,',bad,'sorun'); sys.exit(bool(bad))
