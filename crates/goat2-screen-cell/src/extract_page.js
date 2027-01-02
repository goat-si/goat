// Reads rows of the page, read-only. A row's whole text comes with its fields, so the host masks a secret that a
// page spreads over several cells, and the cell keeps only what is still in that text.
// The answer has no names of its own: Desktop masks names like texts.
(function (spec) {
  // The host gets each text as the page has it: it looks for known secrets letter by letter, and some show only at the start
  // of a line. The cell cleans up after the masking.
  const {max,min,abs,round}=Math;
  const q=(e,s)=>e.querySelector(s),qa=(e,s)=>e.querySelectorAll(s),ga=(e,k)=>e.getAttribute(k),tn=e=>e.tagName;
  const up=e=>e?.parentElement,mt=(e,s)=>e.matches(s),css=e=>getComputedStyle(e),rect=e=>e.getBoundingClientRect();
  const raw=s=>String(s??'').toWellFormed(),flat=s=>s.normalize('NFC').replace(/\s+/g,' ').trim(),it=e=>raw(e.innerText);
  const part=(s,i,n)=>s.slice(i,i+n).replace(/^[\uDC00-\uDFFF]|[\uD800-\uDBFF]$/g,'');
  const tc=e=>e.textContent.trim(),set=x=>new Set(x),map=()=>new Map(),hasE=(a,b)=>a.contains(b),js=JSON.stringify;
  // What a person typed is no page text. The text around an input or textarea never has it.
  const editor=['[contenteditable]:not([contenteditable="false"])','[role="textbox"]','[role="searchbox"]'].map(k=>k+':not(input, textarea)').join();
  // false says that a value is left out. A longer one could be part of a secret that no piece of the row has whole.
  const short=v=>v.length<=2000&&v;
  const textOf=e=>(e.closest(editor+', textarea')||q(e,editor)?false:short(it(e)));
  const linkOf=e=>{
    const l=e.closest('a[href]')??q(e,'a[href]');
    return l&&typeof l.href==='string'&&/^https?:$/.test(l.protocol)&&!l.username&&!l.password?short(l.href):null;
  };
  const labelOf=e=>{const l=raw(ga(e,'aria-label')||ga(e,'alt')||ga(e,'title'));return l===''?null:short(l);};
  const read=(e,g)=>g==='href'?linkOf(e):g==='label'?labelOf(e):textOf(e);
  // A row can have no box of its own (display: contents).
  const isShown=e=>{const rg=document.createRange();rg.selectNodeContents(e);return e.getClientRects().length>0||rg.getClientRects().length>0;};
  // Logical 2D table grid (colspan/rowspan within HTML5 row groups) and label-value bulletin formatting.
  const grids=new WeakMap();
  const rowGrid=tr=>{
    const tb=tn(tr)==='TR'&&tr.closest('table');
    if(!tb)return null;
    let info=grids.get(tb);
    if(!info){
      const m=map(),secs=[tb.tHead,...tb.tBodies,tb.tFoot].filter(Boolean);
      let sp=0;
      for(const trs of secs.length?secs.map(s=>s.rows):[tb.rows]){
        const g=[];
        for(let i=0;i<trs.length;i++){
          const ln=(g[i]??=[]);
          let c=0;
          for(const td of trs[i].cells){
            while(ln[c])c++;
            const cs=max(1,min(200,td.colSpan||1)),rs=ga(td,'rowspan')==='0'?trs.length-i:max(1,min(trs.length-i,td.rowSpan||1));
            sp|=cs>1||rs>1;
            for(let y=0;y<rs;y++)for(let x=0;x<cs;x++)(g[i+y]??=[])[c+x]=td;
            c+=cs;
          }
          m.set(trs[i],ln);
        }
      }
      grids.set(tb,(info={m,sp}));
    }
    const cs=info.m.get(tr);
    return cs&&{cs,sp:info.sp};
  };
  const cellIn=(cs,sel)=>{
    const s=sel.trim().replace(/^>\s*/,'');
    let m=/^(?:(td|th)|:is\(\s*(?:(td|th)|td\s*,\s*th|th\s*,\s*td)\s*\))(?::(first|last|nth)-(child|of-type)(?:\((\d+)\))?)?(?:(?:\s*>\s*|\s+)([^+~].*))?$/i.exec(s),c,tail;
    if(m){
      const tg=(m[1]||m[2])?.toUpperCase(),k=m[3]?.toLowerCase(),p=m[4]?.toLowerCase()==='child'?cs:tg?cs.filter(x=>tn(x)===tg):cs;
      tail=m[6];
      if(!k&&tail){for(const x of set(p))if(!tg||tn(x)===tg){const hit=q(x,tail);if(hit)return hit;}return null;}
      c=k==='last'?p.at(-1):k==='nth'?p[+m[5]-1]:p[0];
      if(c&&tg&&tn(c)!==tg)c=null;
    }else if((m=/^((?:(?:td|th)\s*\+\s*)+(?:td|th))(?:(?:\s*>\s*|\s+)(.+))?$/i.exec(s))){
      const ch=m[1].toUpperCase().split(/\s*\+\s*/),u=cs.filter((x,i)=>x&&x!==cs[i-1]);
      c=ch.every(t=>t===ch[0])?cs.filter(x=>tn(x)===ch[0])[ch.length-1]
        :u.find((_,i)=>i>=ch.length-1&&ch.every((t,k)=>tn(u[i-ch.length+1+k])===t));
      tail=m[2];
    }else return;
    return c?(tail?q(c,tail):c):null;
  };
  // Preserve whitespace after auth/flag labels and guard split card numbers, header lines, and carried rowspan secret rows.
  const noCol=/(?:^|\s)(?:bearer|basic|--?[a-z0-9_-]*(?:token|key|secret|passw\w*|cred\w*))$|[=-]$/i;
  const cue=/\b(?:bearer|basic|authorization|cookie|set-cookie|token|secret|passw\w*|passphrase|api[-_]?key|private[-_]?key|access[-_]?key|cred\w*)\b/i;
  const hdrLine=/(?:^|\n)[ \t]*(?:proxy-)?(?:authorization|cookie|set-cookie)[ \t]*:/i;
  const cardRe=/\d(?:[\s-]?\d){12,18}/;
  const joinVals=vs=>{const fs=vs.filter(Boolean);return fs.length?fs.reduce((a,b)=>a+(noCol.test(a)||/^=/.test(b)?' ':', ')+b):'';};
  const unsafeCar=(row,u)=>u.some(c=>{const o=up(c);if(!o||o===row)return false;const t=it(o);return cue.test(t)||cardRe.test(flat(t));});
  const fmt=(row,wit)=>{
    const rd=e=>wit?it(e):textOf(e),g=rowGrid(row);
    const u=g?g.cs.filter((c,i)=>c&&c!==g.cs[i-1])
      :tn(row)==='DL'?[...row.children].flatMap(c=>tn(c)==='DIV'?[...c.children]:[c]).filter(c=>tn(c)==='DT'||tn(c)==='DD'):0;
    if(!u?.length)return null;
    const kt=g?'TH':'DT',vt=g?'TD':'DD',kv=u.some((c,i)=>tn(c)===kt&&u[i+1]&&tn(u[i+1])===vt);
    if(!kv&&!g?.sp)return null;
    const hasCar=g&&u.some(c=>up(c)&&up(c)!==row);
    if(!wit&&hasCar&&unsafeCar(row,u))return false;
    const joined=u.map(it).join(' ');
    if(!wit&&(cardRe.test(flat(joined))||hdrLine.test(it(row))||hdrLine.test(joined)))return hasCar?false:null;
    const out=[];
    for(let i=0;i<u.length;){
      if(kv&&tn(u[i])===kt&&u[i+1]&&tn(u[i+1])===vt){
        const k=rd(u[i++]),vs=[];
        if(k===false)return false;
        while(i<u.length&&tn(u[i])===vt){const v=rd(u[i++]);if(v===false)return false;vs.push(flat(v));if(g)break;}
        const fk=flat(k),j=joinVals(vs);
        out.push(fk?fk+(noCol.test(fk)||/^=/.test(j)?' ':': ')+j:j);
      }else{const t=rd(u[i++]);if(t===false)return false;out.push(flat(t));}
    }
    const s=out.join(kv?'\n':'\t');
    return wit?[s,joined]:short(s);
  };
  const valsOf=row=>{
    const g=rowGrid(row);
    return spec.fields.map(({selector:s,get})=>{
      if(!s)return(get==='text'?fmt(row,false):null)??read(row,get);
      let el=g?.sp?cellIn(g.cs,s):undefined;
      if(el===undefined){
        el=q(row,s);
        if(!el&&g?.sp)for(const c of set(g.cs))if(c&&!hasE(row,c)&&(el=mt(c,s)?c:q(c,s)))break;
      }
      return el?read(el,get):null;
    });
  };
  const shownRows=()=>[...document.querySelectorAll(spec.rows)].filter(isShown);
  try{
    for(const s of[spec.rows,spec.list?.box])if(s)document.querySelector(s);
    for(const{selector:s}of spec.fields)if(s)document.querySelector(s);
  }catch(_){return['invalid_selector'];}
  const readFrom=(shown,from)=>{
    const rows=[],enc=new TextEncoder();
    let left=spec.maxChars,room=48000;
    for(const row of shown.slice(from,from+spec.maxRows)){
      const vals=valsOf(row),txs=vals.map((v,i)=>spec.fields[i].get==='text'&&v?flat(v):'');
      const tx=it(row),ex=fmt(row,true),g=rowGrid(row),forms=[tx,flat(tx)];
      if(ex)for(const s of ex)forms.push(s,flat(s));
      if(g)for(const c of set(g.cs))if(up(c)&&up(c)!==row){const ot=it(up(c));forms.push(ot,flat(ot));}
      let pcs=[];
      for(const f of set(forms))
        for(let at=0;at===0||at+2800<f.length;at+=800){
          const p=part(f,at,3600),ln=flat(p),h=txs.map(v=>v!==''&&ln.includes(v));
          if(h.includes(true))pcs.push([p,h]);
        }
      const mk=txs.map((_,i)=>String.fromCharCode(97+min(25,pcs.filter(([,h])=>h[i]).length))).join(' ');
      pcs=pcs.map(([p])=>p);
      let ans=[pcs,vals,mk];
      if(enc.encode(js(ans)).length>48000)ans=[[],vals.map((v,i)=>spec.fields[i].get==='text'&&v?false:v),mk];
      left-=ans[1].reduce((n,v)=>n+(v||'').length,0);
      room-=enc.encode(js(ans)).length;
      if(left<0||room<0)break;
      rows.push(ans);
    }
    return['ok',shown.length>from+rows.length,shown.length,rows];
  };
  if(!spec.list)return readFrom(shownRows(),0);
  // A list that scrolls. Its rows can change at any time, so the text and links of all rows before a place make a print.
  const{known,print,before,waitMs,expected:exp,box:boxSel,kept,first,drops,dull}=spec.list;
  const hash=tx=>{
    let a=5381,b=52711;
    for(const ch of tx)[a,b]=[(a*33^ch.codePointAt(0))|0,(b*31+ch.codePointAt(0))|0];
    // Letters, because masks take digits for a part of a secret.
    return[a,b].map(n=>(n>>>0).toString(26).replace(/\d/g,k=>'qrstuvwxyz'[k])).join(' ');
  };
  const prt=rs=>hash(rs.map(r=>[r.textContent,...[r,...qa(r,'a[href],img,[aria-label],[title]')].map(e=>[e.href,e.currentSrc,ga(e,'alt'),ga(e,'aria-label'),ga(e,'title')].join(' ')),'\n'].join('\n')).join(''));
  const scr=e=>e.scrollHeight>e.clientHeight+1&&/auto|scroll/.test(css(e).overflowY);
  const root=document.scrollingElement??document.documentElement;
  const filled=r=>tc(r)!==''||q(r,'img,svg,video,canvas,input')!==null;
  const bxOf=r=>{const rg=document.createRange();rg.selectNodeContents(r);return rect(r.getClientRects().length>0?r:rg);};
  const isPg=e=>e===document.body||e===document.documentElement;
  const scrOf=sh=>{
    const nm=boxSel?document.querySelector(boxSel):null,ins=nm?sh.filter(e=>hasE(nm,e)):[],rs=ins.length?ins:sh;
    if(kept&&nm&&!ins.length)return[[nm,...qa(nm,'*')].find(scr)??nm,'named'];
    const row=rs.findLast(filled)??rs.at(-1);
    let l=up(row);
    while(l&&l!==document.body&&!scr(l))l=up(l);
    const oth=l&&!isPg(l);
    if(nm&&!isPg(nm)&&(!row||hasE(nm,row))&&!/visible|clip/.test(css(nm).overflowY)&&
      (nm.scrollHeight>nm.clientHeight+1||nm.clientHeight<=(oth?l.clientHeight:innerHeight)))return[nm,'named'];
    if(oth&&nm&&nm!==l&&hasE(nm,l))return[l,'named'];
    const early=nm!==null&&!isPg(nm)&&!hasE(nm,row);
    return oth?[l,'other',early]:[document.body.scrollTop>0?document.body:root,'page',early];
  };
  const hldOf=(rs,{iv,sc,inn})=>{
    if(!rs.length)return[sc,false];
    const ar=(a,b)=>{let l=up(a);while(l&&!hasE(l,b))l=up(l);return l;};
    let l=ar(rs[0],rs.at(-1));
    if(rs.length===1){if(inn)return[sc,false];while(!isPg(l)&&l.children.length===1)l=up(l);return[l,true];}
    if(isPg(l)&&iv.length>1)l=ar(iv[0].row,iv.at(-1).row);
    if(!isPg(l))return[l,false];
    return[up(iv.reduce((f,x)=>f&&f.box.bottom>=x.box.bottom?f:x,null)?.row??rs.at(-1)),true];
  };
  const othIn=(l,rs)=>{
    const own=set(rs),hs=set([l]),ot=[];
    for(const r of rs)for(let e=up(r);e&&!hs.has(e);e=up(e))hs.add(e);
    const v=e=>{
      if(own.has(e))return;
      const box=rect(e);
      if(hs.has(e)||(e.children.length>0&&box.height<2))[...e.children].forEach(v);
      else ot.push({el:e,box,kind:tn(e)+' '+ga(e,'class')});
    };
    v(l);
    return ot.sort((a,b)=>a.box.top-b.box.top);
  };
  const ownIn=(l,rs,ot)=>{
    const io=e=>{while(up(e)&&up(e)!==l)e=up(e);return e;};
    const its=new Map(rs.map(r=>[io(r),r])),wr=rs.length>1&&its.size===rs.length&&!its.has(rs[0]);
    const ord=rs.map(r=>({row:r,top:bxOf(r).top})).sort((a,b)=>a.top-b.top);
    let at=-1;
    for(const o of ot){while(at+1<ord.length&&ord[at+1].top<=o.box.top)at++;o.owner=wr?its.get(io(o.el)):ord[at]?.row;}
    return wr;
  };
  const hds='h1,h2,h3,h4,h5,h6,dt,[role="heading"],tr:has(>th):not(:has(>td))',ctrls='a[href],button',media='img,svg,video,canvas,iframe,input,button,a[href]';
  const what=e=>tc(e)||[...(mt(e,'img')?[e]:qa(e,'img'))].map(i=>i.currentSrc).join(' ');
  const isEmp=e=>what(e)===''&&!mt(e,media)&&q(e,media)===null;
  const bsd=(rs,vw)=>{
    const[l,loose]=hldOf(rs,vw),al=rs.length===1&&!vw.inn;
    const ot=othIn(al?document.body:l,rs).filter(({el})=>!al||hasE(l,el)||isEmp(el));
    const wr=ownIn(l,rs,ot),ks=map();
    for(const{el,kind,owner}of ot){
      if(!owner)continue;
      if(!ks.has(kind))ks.set(kind,{os:set(),ws:set()});
      ks.get(kind).os.add(owner);ks.get(kind).ws.add(what(el));
    }
    const most=({kind,owner})=>owner&&(ks.get(kind).os.size-1)*(wr?2:1.25)>=rs.length-1;
    return{ot,loose,wr,ks,most,half:max(vw.us,20)/2};
  };
  const gapsIn=(rs,st,{ot,loose,wr,most,half})=>{
    if(loose&&rs.length>1)return[];
    const bx=rs.map(bxOf);
    return ot.filter(o=>{
      const{el,box:b}=o;
      if(b.bottom<=st+1||b.height<=half||b.width<=half||(wr&&o.owner)||most(o))return false;
      if(!isEmp(el)||css(el).visibility==='hidden'||!bx.some(r=>r.top>=b.bottom-2))return false;
      return!bx.some(r=>r.top<b.bottom-2&&r.bottom>b.top+2&&r.left<b.right-2&&r.right>b.left+2);
    });
  };
  const stdIn=(rs,{edge,low,us},{ot,loose,ks,most,half},cl)=>{
    if(low>=edge-1)return false;
    const used=set();
    const bl=o=>{
      const{el,kind,owner}=o;
      if(what(el)===''||rs.length<2||!most(o))return false;
      if(ks.get(kind).ws.size<2&&!mt(el,ctrls)&&!q(el,ctrls))return false;
      const k=rs.indexOf(owner)+' '+kind;
      return!used.has(k)&&used.add(k);
    };
    const isH=({el,box})=>mt(el,hds)&&rs.some(r=>abs(bxOf(r).top-box.bottom)<half);
    let end=low;
    const lf=ot.filter(o=>{
      const{el,box:b}=o;
      if(b.top>=edge-1||b.height<1||b.bottom<=low+2||cl.includes(o))return false;
      if((loose&&b.height>=us*2&&what(el)!=='')||css(el).visibility==='hidden')return false;
      if(!bl(o)&&!isH(o))return true;
      end=max(end,b.bottom);
      return false;
    });
    return lf.some(({box:b})=>(b.top>=low&&b.height>half)||min(b.bottom,edge)-(b.top>=end-2?end:low)>half);
  };
  const wds=r=>hash(flat(raw(r.textContent)));
  const shortr=sh=>{
    if(!known||!first.length)return false;
    const now=sh.slice(0,50).map(wds),th=first.filter(w=>now.includes(w));
    return th.length<first.length-1||th.some(w=>now.indexOf(w)<first.indexOf(w));
  };
  const rep=set();
  const plOf=(sh,lossy)=>{
    const[sc,kind,early]=scrOf(sh),inn=kind!=='page',rs=inn?sh.filter(r=>hasE(sc,r)):sh;
    const st=inn?rect(sc).top+sc.clientTop:0,h=inn?sc.clientHeight:innerHeight,edge=st+h;
    const iv=rs.map(row=>({row,box:bxOf(row)})).filter(({box:b})=>b.bottom>st+1&&b.top<edge-1);
    const bx=rs.filter(filled).map(bxOf).sort((a,b)=>a.bottom-b.bottom);
    let reach=!iv.length&&bx.length?max(edge,bx[0].top):edge;
    for(const b of bx){if(b.top-reach>h/2)break;reach=max(reach,b.bottom);}
    const hs=iv.map(({box})=>box.height).sort((a,b)=>a-b),us=hs[hs.length>>1]??0;
    const has=v=>v!==null&&v!==''&&(typeof v!=='string'||flat(v)!=='');
    const seen=set(),all=iv.map(({row})=>valsOf(row));
    let ld=!sh.length&&known>0;
    for(const[at,{row,box:b}]of iv.entries()){
      const vs=all[at];
      if(!vs.some(has)){if(tc(row)===''?filled(row)||(b.height>us/2&&b.height<us*2):vs.includes(''))ld=true;continue;}
      const sg=js(vs);
      if(seen.has(sg))rep.add(sg);
      seen.add(sg);
      if(exp.some(i=>!has(vs[i])))ld=true;
    }
    if([...seen].some(s=>rep.has(s)))ld=true;
    const low=max(st,...iv.map(({box})=>box.bottom))-1;
    let gap=false,emp=[];
    if(rs.length||inn){
      const vw={st,edge,low,us,sc,inn,iv},bs=bsd(rs,vw),gs=gapsIn(rs,st,bs);
      gap=gs.length>0;
      const op=gs.filter(({kind:k})=>!dull.includes(hash(k)));
      emp=op.filter(({box})=>box.top<edge-1).map(({kind:k})=>hash(k));
      if(stdIn(rs,vw,bs,gs.filter(g=>!op.includes(g))))ld=true;
      if(lossy){if(emp.length)ld=true;reach=min(reach,...op.map(({box})=>box.top).filter(x=>x>=edge-1));}
    }
    const blank=before===null&&(early||(all.length>1&&spec.fields.some((_,i)=>all.every(v=>v[i]===''))));
    // Not named top: the host takes that for the window and refuses the script.
    const off=sc.scrollTop;
    return{below:round(reach-edge),h,inn,off:round(off),room:sc.scrollHeight-sc.clientHeight-off>1,
      ahead:bx.length>0&&bx.at(-1).bottom>edge+1,ld,blank,kind,gap,emp};
  };
  const pause=()=>new Promise(resolve=>setTimeout(resolve,60));
  return(async()=>{
    const end=performance.now()+waitMs;
    let was;
    for(;;){
      const sh=shownRows(),gone=drops||shortr(sh),pl=plOf(sh,before===null||gone);
      const same=!known||(sh.length>=known&&prt(sh.slice(0,known))===print);
      const moved=before!==null&&pl.off!==before&&pl.ahead;
      if(performance.now()>=end||(pl.off===was&&!pl.ld&&!pl.blank&&(!same||sh.length>known||moved))){
        const from=same?known:0,got=readFrom(sh,from);
        const{below,h,inn,off,room,ld,kind,gap,emp}=pl;
        // The break keeps Desktop from masking the rest after a row that ends in "password=".
        return[...got,'\n',[below,h,inn,off,room,ld,kind,gap,gone,emp.slice(0,9),sh.slice(0,3).map(wds)],from,prt(sh.slice(0,from+got[3].length))];
      }
      was=pl.off;
      await pause();
    }
  })();
})
