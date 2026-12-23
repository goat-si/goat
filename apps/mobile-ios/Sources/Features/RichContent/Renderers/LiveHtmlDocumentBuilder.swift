import Foundation
import Security
import SwiftUI

#if canImport(WebKit)
import WebKit
#endif
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// MARK: - Hardened HTML Document & Script Builder

/// Constructs CSP-hardened, theme-synced HTML documents, isolated content-world bridge scripts,
/// reload-free theme updates, and incremental fragment patches.
public enum LiveHtmlDocumentBuilder {
    /// Zero-dependency offline Chart + GoatViz runtime (`packages/goat2-client/src/shared/vizChartRuntime.ts`).
    /// Injected lazily only when HTML uses `new Chart(...)`, `GoatViz`, or Chart.js CDN tags.
    public static let offlineChartRuntimeScript: String = ###"""
    (()=>{const t=(t,e=",")=>t.split(e),[e,n,r,o,i,s,a,l,c,d,f,h,u,p,x,g,$,m,y,v,b,M,w,k,L]=t("forEach,length,toFixed,width,height,clientWidth,clientHeight,style,backgroundColor,borderColor,display,canvas,label,data,muted,border,parentElement,auto,block,innerHTML,title,labels,datasets,options,plugins"),C="100%",A=window,Z=document,z=Object.assign,{max:R,min:_,round:S,abs:V,cos:E,sin:H,floor:T,ceil:B,hypot:P,PI:D}=Math,I=2*D,N={},W=new Set,j=Array.isArray,F=t=>j(t)?t:[],O=isFinite,q=t=>"string"==typeof t,X=parseFloat,Y=(t,e)=>z(Z.createElement(t),e),G=t=>Z.getElementById(t),K=(t,e)=>t.getAttribute?.(e),U=t=>t&&A.getComputedStyle?.(t),J=t=>t.getBoundingClientRect(),Q="__goatChartRuntimeInit";if(A[Q])return;A[Q]=1;let tt=0,et=0;const nt={};{const n=t("M22 12A10 10 0 1 1 2 12a10 10 0 0 1 20 0Z, 0 1 1 , 0 0 1 , 0 0 0 , 0 1 0 ,l10 5 10-5,a9 3,M12 ,arrow-,-chart,trending-,a4 4, 0 1 1-,v3M,M16 ,M22 ");let r="+up=}7l-9 9-5-5-6 6>7h6v6|+down=}17l-9-9-5 5-6-6>17h6v-6|bar*=:20V10M18 20V4M6 20v-4|line*=M3 3v18h18M19 9l-5 5-4-4-3 3|pie*=M21 16A10 10!8 3}12A10 10$12 2v10Z|activity=}12h-4l-3 9-6-18-3 9H2|check=M20 6L9 17l-5-5|check-circle=@M9 12l2 2 4-4|x=M18 6L6 18M6 6l12 12|alert-triangle=:3L2 20h20Z:9v4:17h.01|info=@:16v-4:8h.01|&up=:19V5M5 12l7-7 7 7|&down=:5v14M19 12l-7 7-7-7|&right=M5 12h14:5l7 7-7 7|clock=@:6v6l4 2|calendar=M3 5h18v16H3Z>2v4M8 2v4M3 10h18|cpu=M4 4h16v16H4ZM9 9h6v6H9ZM9 1?15 1?9 20?15 20?20 9h3M20 14h3M1 9h3M1 14h3|database=M3 5~%18 0~ 0 1 0-18 0M3 5v14~$18 0V5M3 12~$18 0|globe=@M2 12h20:2a15 15#0 20a15 15#0-20Z|layers=:2L2 7^ZM2 17^M2 12^|zap=M13 2L3 14h9l-1 8 10-12h-9Z|users=>21v-2; 0 0 0-8 0v2M13 7;<8 0;#8 0Z}21v-2; 0 0 0-3-4>3;#0 8|dollar=:2v20M17 5H9a3.5 3.5$0 7h6a3.5 3.5#0 7H6|target=@M18 12a6 6<12 0a6 6#12 0ZM14 12a2 2<4 0a2 2#4 0Z";n[e]((t,e)=>r=r.replaceAll("@!#$%^~:&*+;<?>}"[e],t)),t(r,"|")[e](e=>{const[n,r]=t(e,"=");nt[n]=r})}const rt=()=>{const e=Z.documentElement,n=U(e),r=e?!e.classList.contains("light"):1,o=t(r?"#60a5fa #2dd4bf #fbbf24 #c084fc #fb7185 #a3e635 #f3f4f6 #9ca3af #ffffff24 #18181b":"#2563eb #0d9488 #d97706 #9333ea #e11d48 #65a30d #111827 #6b7280 #0f172a24 #fff"," "),i=(t,e)=>n?.getPropertyValue("--"+t).trim()||(q(e)?e:o[e]);return{dark:!!r,palette:o.slice(0,6).map((t,e)=>i("chart-"+(e+1),e)),fg:i("foreground",6),muted:i("muted-foreground",7),border:i(g,8),card:i("card",9),accent:i("accent",0),font:i("font-sans","system-ui,sans-serif")}},ot=t=>{if("number"!=typeof t||!O(t))return"";const e=V(t);return e>=1e9?+(t/1e9)[r](2)+"B":e>=1e6?+(t/1e6)[r](2)+"M":e>=1e4?+(t/1e3)[r](1)+"K":""+ +t[r](e>=100?1:e>=1?2:3)},it=(t,e)=>{(t=O(t)?t:0)==(e=O(e)?e:1)&&(t?t>0?t=0:e=0:e=1);const n=(e-t)/4,r=10**T(Math.log10(n)),o=n/r,i=(o<=1?1:o<=2?2:o<=5?5:10)*r,s=T(t/i)*i,a=B(e/i)*i,l=[],c=_(10,R(2,S((a-s)/i)+1));for(let t=0;t<c;t++){const e=s+t*i;l.push(V(e)<1e-9*i?0:+e.toPrecision(10))}return{min:l[0],max:l[c-1],vs:l}},st=(t,e)=>{if(q(t)&&"#"==t[0]&&(7==t[n]||4==t[n])){let r=t.slice(1);3==r[n]&&(r=r[0]+r[0]+r[1]+r[1]+r[2]+r[2]);const o=parseInt(r,16);if(O(o))return`rgba(${o>>16&255},${o>>8&255},${255&o},${e})`}return q(t)?t:`rgba(96,165,250,${e})`},at=(t,e,r,o)=>{const i=t&&(t[c]||t[d]),s=o??e;return j(i)?i[s%i[n]]||r[s%r[n]]:q(i)&&i?i:r[s%r[n]]},lt=()=>{et&&(et[l][f]="none")},ct=t=>t?q(t)?Z.querySelector(t)||G(t):t[h]||t:0,dt=t=>!(!t||!1===t.isConnected),ft=(t,n,r)=>r[e](([e,r])=>t[(n?"add":"remove")+"EventListener"](e,r));function ht(t,e={}){if(!(this instanceof ht))return new ht(t,e);const n=this,r=ct(t);if(!r)throw Error("Chart target");const s="CANVAS"==r.tagName,a=s?r:r.querySelector(h)||r.appendChild(Y(h)),c=a[l]||{},d=s&&!(!c[o]||c[o]==m||c[o]==C),u=s&&!(!c[i]||c[i]==m),[x,g,v,b]=a.__s||(a.__s=s?[d,u,d?0:+K(a,o)||0,u?0:+K(a,i)||0]:[0,0,0,0]);!x&&(c[o]=v?R(180,S(v))+"px":C,c[f]=y),ht.getChart(a)?.destroy(),z(n,{id:++tt,[h]:a,ctx:a.getContext("2d"),config:e,[p]:e[p]||{[M]:[],[w]:[]},[k]:e[k]||{},o:{},u:[],M:[],$:0,w:x,h:g,f:v,g:b,L:0}),N[n.id]=n,a.__g=n.id;const L=t=>{const e=J(a);return[t.clientX-e.left,t.clientY-e.top]},V=t=>{const[e,r]=L(t),s=t.clientX,a=t.clientY;let c=0,d=1e9;for(const t of n.u)if(null!=t.w){if(e>=t.x&&e<=t.x+t.w&&r>=t.y&&r<=t.y+t.h){c=t;break}}else{const n=P(e-t.x,r-t.y);n<=(t.r||18)&&n<d&&(d=n,c=t)}if(!c||!c.t)return lt();et=et||G("goat-viz-tooltip")||Z.body.appendChild(Y("div",{id:"goat-viz-tooltip"}));const h=et[l];et.textContent=c.t,h[f]=y;const u=J(et);h.left=R(6,_((A.innerWidth||400)-u[o]-6,s+10))+"px",h.top=(a-u[i]-10<6?a+12:a-u[i]-10)+"px"};ft(a,1,n.p=[["pointermove",V],["pointerdown",V],["pointerleave",lt],["click",t=>{const[e,r]=L(t),o=n.M.find(t=>e>=t.x&&e<=t.x+t.w&&r>=t.y&&r<=t.y+t.h);o&&(n.o[o.k]=!n.o[o.k],n.render())}]]);const E=a[$];"undefined"!=typeof ResizeObserver&&E&&(n.m=new ResizeObserver(()=>n.resize())).observe(E),W.add(n.Z={a:()=>!n.$&&dt(a),r:()=>{try{n.render()}catch{}},x:()=>n.destroy()}),n.render()}A.addEventListener("themechange",()=>W[e](t=>t.a()?t.r():(t.x(),W.delete(t)))),z(ht,{defaults:{color:"", [d]:"",font:{family:"",size:11},[L]:{legend:{[f]:!0},tooltip:{enabled:!0}}},register:()=>{},registerables:[],instances:N,getChart:t=>N[t]||N[ct(t)?.__g]});const ut=ht.prototype;ut.update=ut.resize=function(){!this.$&&this.render()},z(ut,{reset(){this.o={},this.update()},toBase64Image(){return this[h].toDataURL?.()||""},destroy(){const t=this;if(!t.$){t.$=1,lt(),ft(t[h],0,t.p);try{t.m?.disconnect(),delete t[h].__g}catch{}delete N[t.id],W.delete(t.Z)}},render(){const r=this,y=r.ctx;if(!y||r.$)return;const[v,C,Z,z,P,N,W,Y,G]=t("fillStyle,strokeStyle,fillRect,lineTo,moveTo,closePath,stroke,font,lineWidth"),K=t("left,center,right"),J=t("middle,top"),Q=rt(),tt=Q.palette,et=r[k]||{},nt=et[L]||{},lt=r[p]||{},ct=(""+(r.config.type||"bar")).toLowerCase(),dt=F(lt[M]),ft=F(lt[w]),ht=r[h],ut=ht[l]||{},pt=ht[$],xt=U(pt),gt=t=>X(xt?.["padding"+t])||0,$t=t=>pt?R(0,(pt[t?a:s]||0)-gt(t?"Top":"Left")-gt(t?"Bottom":"Right")):0,mt=R(180,S(r.f||(r.w?ht[s]||X(ut[o])||520:$t()||ht[s]||520)));let yt=0;if(!r.g&&!r.h&&pt&&!(pt.children?.[n]>1)){const t=pt[l]?.[i],e=$t(1);if(X(t)>0&&/^\s*[\d.]+[a-z]/i.test(t))yt=e;else if(!r.L&&t!=m){ut[i]="0px";const t=$t(1);(ht[a]||0)<2&&V(t-e)<=2&&(yt=t)}}const vt=R(150,S(r.g||(r.h?ht[a]||X(ut[i])||240:yt>120?yt:r.L||240))),bt=_(A.devicePixelRatio||1,3),Mt=()=>y.beginPath(),wt=t=>{y[v]=t,y.fill()},kt=(t,e=1)=>{y[C]=t,y[G]=e,y[W]()},Lt=(t,e,n,r)=>{Mt(),y[P](t,e),y[z](n,r),y[W]()},Ct=(t,e,n,r=0,o=0)=>{y.textAlign=K[r],y.textBaseline=J[o],y.fillText(t,e,n)},At=(t,e,n,r,o)=>{Mt(),y.arc(t,e,n,0,I),wt(r),o&&kt(o,1.5)},Zt=(t,n)=>{Mt(),t[e](([t,e],n)=>n?y[z](t,e):y[P](t,e)),n&&y[N]()},zt=t=>r.u.push(t),Rt=t=>r.o[t],_t=t=>t[p]||[],St=t=>y.measureText(t)[o],Vt=t=>dt[t]||"#"+(t+1),Et=(t,e=96)=>{let r=""+t;if(St(r)<=e)return r;for(;r[n]>1&&St(r+"…")>e;)r=r.slice(0,-1);return r+"…"},Ht="12px "+Q[Y];r.L=vt,ht[o]=S(mt*bt),ht[i]=S(vt*bt),!r.h&&(ut[i]=vt+"px"),y.setTransform(bt,0,0,bt,0,0),y.clearRect(0,0,mt,vt),r.u=[],r.M=[];let Tt=10;const Bt=nt[b];Bt?.[f]&&Bt.text&&(y[v]=Q.fg,y[Y]="600 13px "+Q[Y],Ct(""+Bt.text,10,Tt,0,1),Tt+=22);const Pt=/^(pie|doughnut|polararea)$/.test(ct);if(!1!==nt.legend?.[f]&&(Pt?dt[n]:ft[n]>1)){const t=Pt?dt.map((t,e)=>({k:"s"+e,l:""+t,c:at(ft[0],0,tt,e)})):ft.map((t,e)=>({k:"d"+e,l:""+(t[u]||"S"+(e+1)),c:at(t,e,tt)}));y[Y]=Ht;let e=10,n=Tt+8;for(const o of t){const t=St(o.l)+20;e+t>mt-10&&e>10&&(e=10,n+=18),y.globalAlpha=Rt(o.k)?.35:1,y[v]=o.c,y[Z](e,n-4,9,9),y[v]=Q[x],Ct(o.l,e+13,n+1),y.globalAlpha=1,r.M.push({x:e,y:n-7,w:t-4,h:15,k:o.k}),e+=t}Tt=n+14}if(Pt){const t=ft[0]||{},r=[];let o=0,i=0;if(_t(t)[e]((e,n)=>{e=+e,!Rt("s"+n)&&O(e)&&e>0&&(r.push({v:e,l:""+Vt(n),c:at(t,0,tt,n)}),o+=e,i=R(i,e))}),!o)return;const s=mt/2,a=Tt+(vt-Tt-10)/2,l=R(28,_(mt-28,vt-Tt-20)/2),c=et.cutout,d="doughnut"==ct?q(c)?X(c)/100:c>1?c/l:+c||.56:0,f=d?l*R(.1,_(.85,d)):0,h="polararea"==ct;let u=-D/2;for(const t of r){const e=h?I/r[n]:t.v/o*I,c=u+e,d=h?l*t.v/i:l;Mt(),f?(y.arc(s,a,d,u,c),y.arc(s,a,f,c,u,1)):(y[P](s,a),y.arc(s,a,d,u,c)),y[N](),wt(h?st(t.c,.75):t.c),kt(Q.card,1.5);const p=u+e/2,x=f?(f+d)/2:.62*d;zt({x:s+E(p)*x,y:a+H(p)*x,r:R(16,.35*d),t:`${t.l}: ${ot(t.v)} (${S(t.v/o*1e3)/10}%)`}),u=c}return}if("radar"==ct){const t=R(3,dt[n]),r=mt/2,o=Tt+(vt-Tt-12)/2,i=R(28,_(mt-76,vt-Tt-44)/2),s=(e,n)=>{const i=e*I/t-D/2;return[r+E(i)*n,o+H(i)*n]},a=[...Array(t)];let l=0;ft[e]((t,n)=>!Rt("d"+n)&&_t(t)[e](t=>O(+t)&&(l=R(l,+t)))),l=l||1,y[C]=Q[g],y[G]=1;for(let t=1;t<5;t++)Zt(a.map((e,n)=>s(n,i*t/4)),1),y[W]();return y[v]=Q[x],y[Y]=Ht,a[e]((t,e)=>{const[n,a]=s(e,i),[l,c]=s(e,i+13);Lt(r,o,n,a),null!=dt[e]&&Ct(Et(dt[e],76),l,c,1)}),void ft[e]((t,e)=>{if(Rt("d"+e))return;const n=at(t,e,tt),r=_t(t);Zt(a.map((e,n)=>{const o=+r[n]||0,a=s(n,i*R(0,o)/l);return zt({x:a[0],y:a[1],r:14,t:`${t[u]||"S"} · ${dt[n]||""}: ${ot(o)}`}),a}),1),wt(st(n,.22)),kt(n,2)})}{y[C]=Q[g],y[v]=Q[x],y[Y]=Ht,y[G]=1;const t="bar"==ct,r=et.scales||{},o=t&&"y"==et.indexAxis,i=!(!r.x?.stacked&&!r.y?.stacked),s=o?_(S(.42*mt),R(72,...dt.map((t,e)=>B(St(""+Vt(e)))+14))):46,a=Tt+6,l=R(60,mt-s-14),f=R(50,vt-a-28),h=a+f+6,$=ft.map((t,e)=>({d:t,i:e})).filter(t=>!Rt("d"+t.i));if("scatter"==ct||"bubble"==ct){const t="bubble"==ct;let n=1e30,r=-1e30,o=1e30,i=-1e30;$[e](t=>_t(t.d)[e](t=>{if(!t)return;const e=+t.x,s=+t.y;O(e)&&O(s)&&(n=_(n,e),r=R(r,e),o=_(o,s),i=R(i,s))})),!O(n)&&(n=o=0,r=i=1);const c=it(n,r),d=it(o,i),p=c.max-c.min||1,x=d.max-d.min||1;return d.vs[e](t=>{const e=a+f-(t-d.min)/x*f;Lt(s,e,s+l,e),Ct(ot(t),s-6,e,2)}),c.vs[e](t=>Ct(ot(t),s+(t-c.min)/p*l,h,1,1)),void $[e](n=>{const r=at(n.d,n.i,tt);_t(n.d)[e](e=>{if(!e)return;const o=+e.x,i=+e.y;if(!O(o)||!O(i))return;const h=s+(o-c.min)/p*l,g=a+f-(i-d.min)/x*f,$=t?R(3,_(28,+e.r||6)):4.5;At(h,g,$,st(r,t?.55:.9),r),zt({x:h,y:g,r:R(12,$+4),t:`${n.d[u]||"S"}: (${ot(o)}, ${ot(i)})`})})})}let m=R(dt[n],1);$[e](t=>m=R(m,F(t.d[p])[n]));let b=t?0:1e30,M=t?0:-1e30;if(i&&t)for(let t=0;t<m;t++){let n=0,r=0;$[e](e=>{const o=+_t(e.d)[t];O(o)&&(o>=0?n+=o:r+=o)}),M=R(M,n),b=_(b,r)}else $[e](t=>_t(t.d)[e](t=>O(+t)&&(M=R(M,+t),b=_(b,+t))));!O(b)&&(b=0,M=1);const w=it(b,M),k=w.max-w.min||1,L=t=>o?s+(t-w.min)/k*l:a+f-(t-w.min)/k*f,A=L(R(w.min,_(w.max,0))),E=o?1:R(1,B(m/R(2,T(l/58))));let H=-1e9;const D=(t,e)=>{const n=Et(t,76),r=St(n);e-r/2>=H+6&&(Ct(n,e,h,1,1),H=e+r/2)};if(w.vs[e](t=>{const e=L(t),n=ot(t);o?(Lt(e,a,e,a+f),Ct(n,e,h,1,1)):(Lt(s,e,s+l,e),Ct(n,s-6,e,2))}),t){const t=(o?f:l)/m;for(let r=0;r<m;r++){const c=(o?a:s)+r*t,d=R(2,.16*t),h=R(4,t-2*d);let p=0,g=0;const b=[];if(y[v]=Q[x],o?Ct(Et(Vt(r),s-10),s-6,c+t/2,2):(r%E==0||r==m-1)&&D(Vt(r),c+t/2),$[e]((t,e)=>{const s=+_t(t.d)[r];if(!O(s))return;const a=at(t.d,t.i,tt,1==$[n]?r:void 0);let l,f,x,m;if(b.push((t.d[u]||"V")+": "+ot(s)),i){const t=s>=0?p:g,e=t+s;s>=0?p=e:g=e,l=L(t),f=L(e),x=c+d,m=h}else l=A,f=L(s),m=R(3,(h-2*($[n]-1))/$[n]),x=c+d+e*(m+2);const M=_(l,f),w=R(1.5,V(f-l));y[v]=a,o?y[Z](M,x,w,m):y[Z](x,M,m,w)}),b[n]){const e=(dt[r]||"")+" · "+b.join(" | ");zt(o?{x:s,y:c,w:l,h:t,t:e}:{x:c,y:a,w:t,h:f,t:e})}}return}const I=t=>1==m?s+l/2:s+t/(m-1)*l;for(let t=0;t<m;t++)(t%E==0||t==m-1)&&D(Vt(t),I(t));$[e](t=>{const r=t.d,o=r[d]||at(r,t.i,tt),i=_t(r),s=+r.tension||0,a=[];for(let t=0;t<m;t++){const e=null==i[t]?NaN:+i[t];a.push(O(e)?{x:I(t),y:L(e),v:e,i:t}:0)}const l=t=>{Mt(),t[e]((e,n)=>{if(n)if(s>0){const r=t[n-1],o=(r.x+e.x)/2;y.bezierCurveTo(o,r.y,o,e.y,e.x,e.y)}else y[z](e.x,e.y);else y[P](e.x,e.y)})};let f=[];const h=()=>{f[n]&&(r.fill&&(l(f),y[z](f[f[n]-1].x,A),y[z](f[0].x,A),y[N](),wt(q(r[c])?r[c]:st(o,.18))),l(f),j(r.borderDash)&&y.setLineDash?.(r.borderDash),kt(o,+r.borderWidth||2),y.setLineDash?.([]),f=[])};a[e](t=>t?f.push(t):h()),h();const p=null!=r.pointRadius?+r.pointRadius:m>36?0:3;a[e](t=>t&&(p>0&&At(t.x,t.y,p,o),zt({x:t.x,y:t.y,r:16,t:`${r[u]||"S"} · ${dt[t.i]||""}: ${ot(t.v)}`})))})}}});const pt='fill="none" stroke="',xt=' stroke-linecap="round"',gt='" stroke-width="1.75"',$t=(t,e,n="")=>`<svg viewBox="${t}"${n}>${e}</svg>`,mt=(t,e)=>`<path d="${t}" ${e}/>`,yt=(t,e)=>{const n={a:()=>dt(t),r:e,x:()=>{}};return W.add(n),e(),n};A.Chart=ht,A.GoatViz={chart:(t,e={})=>{const n=(""+(e.type||"bar")).toLowerCase(),r="horizontal-bar"==n||"horizontal"==e.orientation,o="area"==n,i="donut"==n?"doughnut":o?"line":n.endsWith("-bar")?"bar":n,s=j(e[w])?e[w]:j(e.series)?e.series.map(t=>({[u]:t.name||t[u]||"",[p]:t.points||t.values||t[p]||[],[c]:t.color,[d]:t.color,fill:o})):[{[u]:e[b]||"V",[p]:e.values||[],fill:o}],a={...e[k]};return r&&(a.indexAxis="y"),"stacked-bar"==n&&(a.scales={x:{stacked:1},y:{stacked:1}}),e[b]&&(a[L]={...a[L],[b]:{[f]:1,text:e[b]}}),new ht(t,{type:i,[p]:{[M]:e[M]||[],[w]:s},[k]:a})},sparkline:(e,a,l={})=>{const c=ct(e);if(!c)return 0;const d=F(a).map(Number).filter(O);return yt(c,()=>{if(!d[n])return c[v]="";const e=rt(),a=R(40,+l[o]||c[s]||120),f=R(16,+l[i]||32),h=l.color||e.accent,u=_(...d),p=R(...d)-u||1,x=d.map((t,e)=>`${(1==d[n]?a/2:e/(d[n]-1)*(a-6)+3)[r](1)},${(f-4-(t-u)/p*(f-8))[r](1)}`),g="M"+x.join(" L"),$=t(x[x[n]-1]);c[v]=$t(`0 0 ${a} ${f}`,(!1!==l.fill?mt(`${g} L${$[0]},${f-2} L${t(x[0])[0]},${f-2}Z`,`fill="${st(h,.16)}"`):"")+mt(g,pt+h+gt)+`<circle cx="${$[0]}" cy="${$[1]}" r="2.5" fill="${h}"/>`,` width="100%" height="${f}" preserveAspectRatio="none"`)})},gauge:(t,e,n={})=>{const o=ct(t);if(!o)return 0;const i=+n.min||0,s=O(+n.max)?+n.max:100,a=R(i,_(s,+e||0)),l=s>i?(a-i)/(s-i):0,c=t=>(""+(t||"")).replace(/[<>&]/g,""),d="M14 58A46 46 0 0 1 106 58",f='stroke-width="10"'+xt,h=(t,e,n,r,o="")=>`<text x="60" text-anchor="middle" y="${t}" fill="${e}" font-size="${n}"${o}>${r}</text>`;return yt(o,()=>{const t=rt(),e=n.color||t.accent,i=46*D,s=c(n[u]),p=c(n.unit);o[v]=$t("0 0 120 74",mt(d,`${pt}${t[g]}" ${f}`)+mt(d,`${pt}${e}" ${f} stroke-dasharray="${(l*i)[r](1)} ${i[r](1)}"`)+h(52,t.fg,16,ot(a)+p,' font-weight="600"')+(s?h(68,t[x],12,s):""),' width="100%" style="display:block;max-width:180px;margin:auto"')})},icon:(t,e=16)=>{const n=R(10,_(64,+e||16));return $t("0 0 24 24",`<path d="${nt[t]||nt.info}"/>`,` width="${n}" height="${n}" ${pt}currentColor${gt}${xt}`)},colors:rt}})();
    """###

    private static let chartRuntimeRegex = try? NSRegularExpression(
        pattern: #"\b(?:new\s+(?:window\.)?Chart\s*\(|Chart\.register\b|Chart\.defaults\b|GoatViz\b)|(?:cdn\.jsdelivr\.net/npm/chart\.js|cdnjs\.cloudflare\.com/ajax/libs/Chart\.js|unpkg\.com/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)"#,
        options: [.caseInsensitive]
    )

    private static let externalChartScriptRegex = try? NSRegularExpression(
        pattern: #"<script\b[^>]*\bsrc\s*=\s*(?:"[^"]*(?:cdn\.jsdelivr\.net/npm/chart\.js|cdnjs\.cloudflare\.com/ajax/libs/Chart\.js|unpkg\.com/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)[^"]*"|'[^']*(?:cdn\.jsdelivr\.net/npm/chart\.js|cdnjs\.cloudflare\.com/ajax/libs/Chart\.js|unpkg\.com/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)[^']*')[^>]*>\s*</script>"#,
        options: [.caseInsensitive, .dotMatchesLineSeparators]
    )

    /// Returns `true` when an HTML fragment uses `new Chart(...)`, `GoatViz`, or Chart.js CDN `<script>` tags.
    public static func needsChartRuntime(_ html: String) -> Bool {
        guard !html.isEmpty, let regex = chartRuntimeRegex else { return false }
        return regex.firstMatch(in: html, range: NSRange(html.startIndex..., in: html)) != nil
    }

    /// Strips external Chart.js CDN `<script src="...">` tags so zero blocked-network CSP console errors
    /// fire under `default-src 'none'`, letting the offline `window.Chart` compatibility layer handle them.
    public static func rewriteExternalChartScripts(_ html: String) -> String {
        guard !html.isEmpty, let regex = externalChartScriptRegex else { return html }
        return regex.stringByReplacingMatches(in: html, range: NSRange(html.startIndex..., in: html), withTemplate: "")
    }

    /// Page-world `window.goat` bridge + document-delegated `[data-tab-target]` / `[data-tooltip]` wiring (`P0-06`).
    /// Reads theme directly from DOM attributes (`data-theme` / `.dark`, shared across WKContentWorlds so WebKit
    /// cross-world `CustomEvent.detail` scrubbing never causes stale `window.goat.theme`), delegates tab clicks at
    /// `document` level so patched `#goat-viz-root` nodes work across worlds, and communicates strictly via
    /// `window.postMessage` (zero `bridgeSecret` or `webkit.messageHandlers` exposure).
    public static func buildGoatBridgeScript(colorScheme: ColorScheme) -> String {
        let initialTheme = colorScheme == .dark ? "dark" : "light"
        return """
        (function(){"use strict";
        var fallbackTheme="\(initialTheme)";
        var widgetState=null;
        function readDomTheme(){
          var root=document.documentElement;
          if(!root)return fallbackTheme;
          var attr=root.getAttribute("data-theme");
          if(attr==="dark"||attr==="light")return attr;
          if(root.classList&&root.classList.contains("dark"))return "dark";
          if(root.classList&&root.classList.contains("light"))return "light";
          return fallbackTheme;
        }
        function post(type,extra){
          var payload={__goatBridge:true,type:type};
          if(extra&&typeof extra==="object"){
            var ks=Object.keys(extra);
            for(var i=0;i<ks.length;i++){payload[ks[i]]=extra[ks[i]];}
          }
          try{window.postMessage(payload,"*");}catch(_e){}
        }
        var goatApi={
          get theme(){return readDomTheme();},
          sendPrompt:function(prompt){
            var text=String(prompt==null?"":prompt).trim();
            if(!text)return false;
            post("goat/send-prompt",{prompt:text.slice(0,4000)});
            return true;
          },
          openLink:function(href){
            var url=String(href==null?"":href).trim();
            if(!/^https:\\/\\//i.test(url))return false;
            post("goat/open-link",{href:url});
            return true;
          },
          setState:function(next){
            widgetState=next;
            post("goat/state-write",{state:next});
          },
          getState:function(){return widgetState;},
          reportError:function(msg){post("goat/error",{message:String(msg||"Render error").slice(0,500)});}
        };
        try{Object.defineProperty(window,"goat",{value:Object.freeze(goatApi),writable:false,configurable:false,enumerable:true});}catch(_e){window.goat=goatApi;}
        document.addEventListener("click",function(ev){
          var b=ev.target&&ev.target.closest?ev.target.closest("[data-tab-target]"):null;
          if(!b)return;
          var root=document.getElementById("goat-viz-root")||document.body;
          var tid=b.getAttribute("data-tab-target");
          var grp=b.closest(".nav,.viz-tabs")||root;
          var sibs=grp.querySelectorAll("[data-tab-target]");
          for(var s=0;s<sibs.length;s++){
            var sb=sibs[s],sel=sb===b;
            sb.setAttribute("aria-selected",sel?"true":"false");
            sb.classList.toggle("active",sel);
            var pid=sb.getAttribute("data-tab-target"),p=pid?root.querySelector('[data-tab-panel="'+pid+'"]'):null;
            if(p)p.hidden=!sel;
          }
          if(tid){var ap=root.querySelector('[data-tab-panel="'+tid+'"]');if(ap)ap.hidden=false;}
        },true);
        var tipEl=null;
        function showTip(tg){
          var tx=tg&&tg.getAttribute?tg.getAttribute("data-tooltip"):null;
          if(!tx)return;
          if(!tipEl){tipEl=document.createElement("div");tipEl.id="goat-viz-tooltip";document.body.appendChild(tipEl);}
          tipEl.textContent=tx;tipEl.style.display="block";
          var r=tg.getBoundingClientRect(),tr=tipEl.getBoundingClientRect();
          tipEl.style.left=Math.max(6,Math.min((window.innerWidth||400)-tr.width-6,r.left+(r.width-tr.width)/2))+"px";
          tipEl.style.top=(r.top-tr.height-6<6?r.bottom+6:r.top-tr.height-6)+"px";
        }
        function hideTip(){if(tipEl)tipEl.style.display="none";}
        document.addEventListener("pointerover",function(e){var t=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;if(t)showTip(t);},true);
        document.addEventListener("pointerout",function(e){var t=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;if(t)hideTip();},true);
        })();
        """
    }

    /// Canonical GOAT Viz KitCSS (`packages/shared/src/htmlRender.ts`) including `.viz-table`, `.viz-kpi`,
    /// `.viz-badge`, `.viz-tabs`, `<details>`/`<summary>`, Korean `word-break: keep-all`, and horizontal scroll.
    /// A `document` scrolls itself, so its root never clips (clipping breaks `position: sticky`). Its body has no padding, only a
    /// margin that a page's own reset takes away.
    public static func buildKitCSS(fullscreen: Bool, document: Bool = false) -> String {
        """
        :root{--hairline-width:1px}
        @media (resolution >= 1.5x){:root{--hairline-width:0.5px}}
        *,*::before,*::after{box-sizing:border-box}
        html{background:transparent;color:var(--color-foreground);font-family:var(--font-sans);font-size:max(12px,calc(14px * var(--goat-font-scale,1)));line-height:1.5;-webkit-font-smoothing:antialiased;-webkit-text-size-adjust:100%;scrollbar-width:none}
        html::-webkit-scrollbar{display:none}
        body{margin:\(document ? "16px" : "0");padding:\(fullscreen && !document ? "16px" : "0");background:\(fullscreen || document ? "var(--color-screen)" : "transparent");color:var(--color-foreground);overflow-x:hidden}
        #goat-viz-root{width:100%;min-width:0;overflow-y:\(fullscreen || document ? "visible" : "hidden");touch-action:pan-y}
        p,li,blockquote{line-height:1.65;word-break:keep-all;overflow-wrap:break-word}
        strong,b{font-weight:600}
        .goat-svg-stage{width:100%;display:flex;align-items:center;justify-content:center;padding:8px}
        .goat-svg-stage svg{max-width:100%;height:auto;display:block}
        svg,canvas,img{max-width:100%;display:block}
        a{color:var(--color-focus);text-decoration:underline;text-underline-offset:2px}
        code,kbd,pre,samp{font-family:var(--font-mono)}
        :where(:not(pre)>code){font-size:max(12px,0.86em);padding:1px 5px;border-radius:6px;background:var(--surface-code-well,var(--muted));border:var(--hairline-width) solid var(--color-border)}
        pre{margin:0 0 10px;padding:10px 12px;border-radius:var(--radius);background:var(--surface-code-well,var(--muted));color:var(--code-foreground,var(--color-foreground));border:var(--hairline-width) solid var(--color-border);overflow-x:auto;-webkit-overflow-scrolling:touch;font-size:max(12px,0.92em);line-height:1.55}
        pre code{padding:0;border:0;background:transparent}
        blockquote{margin:0 0 10px;padding:10px 12px;border:var(--hairline-width) solid var(--color-border);border-radius:var(--radius);background:var(--surface-code-well,var(--muted));color:var(--color-foreground)}
        details{margin:0 0 10px;padding:10px 12px;border:var(--hairline-width) solid var(--color-border);border-radius:var(--radius);background:var(--color-card);color:var(--color-foreground)}
        details>summary{cursor:pointer;font-weight:600;list-style:disclosure-closed;padding:2px 0}
        details[open]>summary{list-style:disclosure-open;margin-bottom:8px}
        .viz-table-wrap,.viz-scroll-x{width:100%;max-width:100%;overflow-x:auto;-webkit-overflow-scrolling:touch;touch-action:pan-x pan-y}
        table,.table,.viz-table{width:100%;border-collapse:collapse;font-size:13px;font-variant-numeric:tabular-nums}
        #goat-viz-root>table{display:block;max-width:100%;overflow-x:auto;-webkit-overflow-scrolling:touch}
        th,td,.table th,.table td,.viz-table th,.viz-table td{padding:7px 10px;border-bottom:var(--hairline-width) solid var(--color-border);text-align:left;vertical-align:top}
        th,.table th,.viz-table th{font-size:12px;color:var(--color-foreground-muted);background:var(--muted);font-weight:600}
        .card,.stat-card,.viz-kpi{background:var(--color-card);color:var(--color-foreground);border:var(--hairline-width) solid var(--color-border);border-radius:var(--radius);padding:12px 14px}
        .viz-grid,.stat-grid{display:grid;gap:10px;grid-template-columns:repeat(auto-fit,minmax(min(100%,144px),1fr))}
        .viz-stat{display:flex;flex-direction:column;gap:2px;font-variant-numeric:tabular-nums}
        .viz-stat-value{font-size:clamp(1.2rem,3.5vw,1.65rem);font-weight:600;line-height:1.2;font-variant-numeric:tabular-nums}
        .viz-stat-label{font-size:12px;color:var(--color-foreground-muted)}
        .viz-badge{display:inline-flex;align-items:center;gap:4px;padding:2px 8px;border-radius:999px;font-size:12px;font-weight:600;background:var(--muted);color:var(--color-foreground);border:var(--hairline-width) solid var(--color-border)}
        .viz-row{display:flex;flex-wrap:wrap;align-items:center;gap:8px}
        .viz-controls{display:flex;flex-wrap:wrap;align-items:center;gap:6px;margin-bottom:10px}
        .btn{display:inline-flex;align-items:center;justify-content:center;gap:6px;padding:6px 10px;font-family:inherit;font-size:12px;font-weight:500;line-height:1.2;color:var(--color-foreground);background:var(--color-card);border:var(--hairline-width) solid var(--color-border);border-radius:calc(var(--radius) - 2px);cursor:pointer;text-decoration:none}
        .btn-primary{background:var(--primary);color:var(--primary-foreground);border-color:var(--primary)}
        .viz-tabs,.nav.nav-pills{display:inline-flex;flex-wrap:wrap;gap:4px;padding:3px;background:var(--muted);border:var(--hairline-width) solid var(--color-border);border-radius:var(--radius)}
        .viz-tabs button,.viz-tabs [role='tab'],.nav.nav-pills button,.nav.nav-pills [role='tab']{padding:5px 10px;font-family:inherit;font-size:12px;font-weight:500;color:var(--color-foreground-muted);background:transparent;border:0;border-radius:calc(var(--radius) - 3px);cursor:pointer}
        .viz-tabs [aria-selected='true'],.viz-tabs .active,.nav.nav-pills [aria-selected='true'],.nav.nav-pills .active{background:var(--color-card);color:var(--color-foreground);border:var(--hairline-width) solid var(--color-border);font-weight:600}
        #goat-viz-tooltip{position:fixed;z-index:9999;pointer-events:none;max-width:260px;padding:5px 8px;font-size:12px;line-height:1.35;color:var(--color-foreground);background:var(--surface-overlay,var(--color-card));border:var(--hairline-width) solid var(--color-border);border-radius:6px;display:none}
        """
    }

    /// Page-world zero-egress lockdown injected at `.atDocumentStart` before any author script runs.
    public static let pageWorldEgressLockdownScript: String = """
    (function(){"use strict";
    var d=Object.getOwnPropertyDescriptor(window,"__goatSandboxEgressLocked");
    if(d&&d.value===true&&d.configurable===false&&d.writable===false)return;
    var def=Object.defineProperty,refApply=Reflect.apply;
    function lock(obj,key,val){if(!obj)return;try{delete obj[key];}catch(_e){}try{def(obj,key,{value:val,writable:false,configurable:false,enumerable:false});}catch(_e){}}
    lock(window,"__goatSandboxEgressLocked",true);
    function isBlocked(u){var s=String(u==null?"":u).replace(/[\\u0000-\\u0020]+/g,"").toLowerCase();return s.indexOf("//")===0||/^(?:https?:|wss?:)/.test(s);}
    var blocked=["RTCPeerConnection","webkitRTCPeerConnection","mozRTCPeerConnection","RTCDataChannel","Worker","SharedWorker","WebSocket","EventSource"];
    for(var i=0;i<blocked.length;i++){lock(window,blocked[i],undefined);}
    lock(window,"open",function(){return null;});
    if(typeof navigator!=="undefined"&&navigator){lock(navigator,"serviceWorker",undefined);lock(navigator,"mediaDevices",undefined);lock(navigator,"sendBeacon",function(){return false;});}
    if(typeof window.fetch==="function"){var origFetch=window.fetch;lock(window,"fetch",function(input,init){var u=typeof input==="string"?input:(input&&typeof input==="object"&&"url" in input?input.url:String(input));if(isBlocked(u)){return Promise.reject(new TypeError("Sandbox network egress blocked"));}return refApply(origFetch,this,[input,init]);});}
    if(typeof window.XMLHttpRequest==="function"&&window.XMLHttpRequest.prototype&&typeof window.XMLHttpRequest.prototype.open==="function"){var origOpen=window.XMLHttpRequest.prototype.open;lock(window.XMLHttpRequest.prototype,"open",function(m,u){if(isBlocked(u)){throw new TypeError("Sandbox network egress blocked");}return refApply(origOpen,this,arguments);});}
    })();
    """

    /// Builds the isolated `.defaultClient` content-world observer script so untrusted author scripts
    /// in `.page` world cannot access `webkit.messageHandlers` or `bridgeSecret`.
    public static func buildIsolatedBridgeScript(bridgeSecret: String, enableMcpRelay: Bool = false) -> String {
        let encodedSecret = LiveHtmlSecurityPolicy.serializeJSONLiteral(bridgeSecret)
        let mcpRelaySnippet: String
        if enableMcpRelay {
            mcpRelaySnippet = """
            var mcpHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.mcpAppHandlerName)?handlers.\(LiveHtmlSecurityPolicy.mcpAppHandlerName):null;
            window.addEventListener("message",function(ev){
              if(ev.source!==window)return;
              var d=ev.data;
              if(!d||typeof d!=="object"||d.jsonrpc!=="2.0"||typeof d.method!=="string")return;
              if(mcpHandler){try{mcpHandler.postMessage({secret:secret,message:d});}catch(_e){}}
            });
            """
        } else {
            mcpRelaySnippet = ""
        }
        let fallbackClickListener = """
        document.addEventListener("click",function(ev){
          if(!ev.isTrusted)return;
          var anchor=ev.target&&ev.target.closest?ev.target.closest("a[href]"):null;
          if(!anchor)return;
          var href=anchor.getAttribute("href")||"";
          if(/^https:\\/\\//i.test(href)){
            ev.preventDefault();
            if(linkHandler){try{linkHandler.postMessage({secret:secret,href:href});}catch(_e){}}
          }else if(href.charAt(0)!=="#"){
            ev.preventDefault();
          }
        },true);
        """
        let rustLinkBridge: String
        let clickListenerSnippet: String
        #if canImport(GoatClientCore)
        if let rustIsolated = RustRichContentBridge.buildIsolatedBridgeScript(bridgeSecret: bridgeSecret) {
            rustLinkBridge = rustIsolated
            clickListenerSnippet = ""
        } else {
            rustLinkBridge = ""
            clickListenerSnippet = fallbackClickListener
        }
        #else
        rustLinkBridge = ""
        clickListenerSnippet = fallbackClickListener
        #endif
        return """
        \(rustLinkBridge)
        (function(){"use strict";
        var secret=\(encodedSecret);
        var handlers=window.webkit&&window.webkit.messageHandlers?window.webkit.messageHandlers:null;
        var heightHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.heightHandlerName)?handlers.\(LiveHtmlSecurityPolicy.heightHandlerName):null;
        var readyHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.readyHandlerName)?handlers.\(LiveHtmlSecurityPolicy.readyHandlerName):null;
        var linkHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.openLinkHandlerName)?handlers.\(LiveHtmlSecurityPolicy.openLinkHandlerName):null;
        var errorHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.runtimeErrorHandlerName)?handlers.\(LiveHtmlSecurityPolicy.runtimeErrorHandlerName):null;
        // RN reportError (LiveVisualWebView.tsx:561-574): script errors and unhandled rejections, ResizeObserver noise skipped.
        function reportError(msg){
          var text=String(msg||"Render error");
          if(text.indexOf("ResizeObserver loop")!==-1)return;
          if(errorHandler){try{errorHandler.postMessage({secret:secret,message:text.slice(0,500)});}catch(_e){}}
        }
        if(!window.__goatErrorsHooked){
          window.__goatErrorsHooked=true;
          window.addEventListener("error",function(e){reportError(e&&(e.message||String(e.error||"")));});
          window.addEventListener("unhandledrejection",function(e){var r=e&&e.reason;reportError(r&&r.message?r.message:String(r||"Unhandled rejection"));});
        }
        window.addEventListener("message",function(ev){
          if(ev.source!==window)return;
          var d=ev.data;
          if(!d||typeof d!=="object"||d.__goatBridge!==true)return;
          if(d.type==="goat/open-link"&&typeof d.href==="string"&&/^https:\\/\\//i.test(d.href)){
            if(linkHandler){try{linkHandler.postMessage({secret:secret,href:d.href});}catch(_e){}}
          }else if(d.type==="goat/send-prompt"&&typeof d.prompt==="string"){
            var pHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.mcpAppHandlerName)?handlers.\(LiveHtmlSecurityPolicy.mcpAppHandlerName):null;
            if(pHandler){try{pHandler.postMessage({secret:secret,message:{jsonrpc:"2.0",method:"goat/send-prompt",params:{prompt:d.prompt.slice(0,4000)}}});}catch(_e){}}
          }else if(d.type==="goat/error"&&typeof d.message==="string"){
            reportError(d.message);
          }
        });
        \(mcpRelaySnippet)
        var lastH=0,rafId=0;
        function measureHeight(){
          var root=document.getElementById("goat-viz-root")||document.body;
          if(!root)return 0;
          var rect=root.getBoundingClientRect();
          return Math.ceil(Math.max(root.scrollHeight||0,Math.ceil(rect.height||0)));
        }
        function reportHeight(){
          var h=measureHeight();
          if(h>0&&Math.abs(h-lastH)>=2){
            lastH=h;
            if(heightHandler){try{heightHandler.postMessage({secret:secret,height:h});}catch(_e){}}
          }
        }
        function scheduleMeasure(){
          if(rafId)return;
          rafId=window.requestAnimationFrame(function(){rafId=0;reportHeight();});
        }
        \(clickListenerSnippet)
        function finishReveal(){
          reportHeight();
          window.requestAnimationFrame(function(){
            window.requestAnimationFrame(function(){
              reportHeight();
              if(readyHandler){try{readyHandler.postMessage({secret:secret,ready:true});}catch(_e){}}
            });
          });
        }
        if(document.readyState==="complete"){finishReveal();}else{window.addEventListener("load",finishReveal);}
        if(typeof ResizeObserver!=="undefined"){
          var ro=new ResizeObserver(scheduleMeasure);
          var r=document.getElementById("goat-viz-root")||document.body;
          if(r)ro.observe(r);
          scheduleMeasure();
        }
        if(typeof MutationObserver!=="undefined"){
          var mo=new MutationObserver(scheduleMeasure);
          var mr=document.getElementById("goat-viz-root")||document.body;
          if(mr)mo.observe(mr,{childList:true,subtree:true,attributes:true});
        }
        })();
        """
    }

    /// Builds the complete hardened HTML document loaded at `about:blank`.
    /// Note: For `.svg` mode, CSP uses `script-src 'none'` (strictly static, zero inline script tags).
    /// When `isFinal == false`, author `<script>` tags are stripped so non-final streaming shells never execute scripts prematurely.
    public static func buildDocument(
        fragment: String,
        mode: LiveHtmlRenderMode,
        palette: GoatColorPalette,
        colorScheme: ColorScheme,
        bridgeSecret: String,
        fontScale: CGFloat = 1.0,
        fullscreen: Bool = false,
        isFinal: Bool = true
    ) -> String {
        let chartNeeded = mode != .svg && needsChartRuntime(fragment)
        let preprocessed = mode == .svg ? fragment : rewriteExternalChartScripts(fragment)
        #if canImport(GoatClientCore)
        // The shared core cuts a longer fragment, so a visual saved as an artifact past that size is built below.
        if preprocessed.utf8.count <= LiveHtmlSecurityPolicy.maxFragmentBytes, let built = RustRichContentBridge.buildLiveHtmlDocument(
            fragment: preprocessed,
            mode: mode,
            palette: palette,
            colorScheme: colorScheme,
            bridgeSecret: bridgeSecret,
            fontScale: fontScale,
            fullscreen: fullscreen,
            compact: false,
            isFinal: isFinal,
            includeIsolatedBridgeScript: true
        ) {
            return RustRichContentBridge.augmentLiveHtmlDocument(
                built.html,
                mode: mode,
                colorScheme: colorScheme,
                fullscreen: fullscreen,
                isFinal: isFinal,
                includeChartRuntime: chartNeeded
            )
        }
        #endif
        let appearance = colorScheme == .dark ? "dark" : "light"
        let sanitizedBody = LiveHtmlSecurityPolicy.sanitizeFragment(preprocessed, mode: mode, stripScripts: !isFinal)
        let themeCSS = LiveHtmlThemeTokens.rootCSSRule(for: palette, colorScheme: colorScheme, fontScale: fontScale)
        let csp = LiveHtmlSecurityPolicy.csp(for: mode)

        let renderedContent: String
        if mode == .svg {
            renderedContent = #"<div class="goat-svg-stage">"# + sanitizedBody + "</div>"
        } else {
            renderedContent = sanitizedBody
        }

        let kitCSS = buildKitCSS(fullscreen: fullscreen)

        // Keep static `.svg` documents 100% script-free (`script-src 'none'`).
        // For interactive documents, include the zero-egress lockdown, the secret-free `window.goat` bridge,
        // and lazily inject the offline Chart/GoatViz runtime when finalized HTML uses charts.
        // The secret-authenticated height/ready/link bridge runs strictly in `.defaultClient` WKContentWorld.
        _ = bridgeSecret
        let headScriptTag: String
        if mode == .svg {
            headScriptTag = ""
        } else {
            let bridgeTag = "<script>\(buildGoatBridgeScript(colorScheme: colorScheme))</script>"
            let chartTag = (isFinal && chartNeeded)
                ? "<script id=\"goat-viz-chart-runtime\">\(offlineChartRuntimeScript)</script>"
                : ""
            headScriptTag = "<script>\(pageWorldEgressLockdownScript)</script>\(bridgeTag)\(chartTag)"
        }

        return """
        <!doctype html>
        <html class="\(appearance)" data-theme="\(appearance)">
        <head>
        <meta charset="utf-8">
        <meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
        <meta http-equiv="x-dns-prefetch-control" content="off">
        <meta http-equiv="Content-Security-Policy" content="\(csp)">
        <style id="goat-theme">\(themeCSS)\(kitCSS)</style>
        \(headScriptTag)
        </head>
        <body><div id="goat-viz-root">\(renderedContent)</div></body>
        </html>
        """
    }

    /// Generates a guaranteed syntactically valid, reload-free JavaScript snippet that updates theme variables
    /// live on Light/Dark switch (JSON-serialized so quoted font stacks never break JS syntax).
    public static func buildThemeUpdateScript(
        palette: GoatColorPalette,
        colorScheme: ColorScheme,
        fontScale: CGFloat = 1.0
    ) -> String {
        let modeName = colorScheme == .dark ? "dark" : "light"
        let pairs = LiveHtmlThemeTokens.cssVariables(for: palette, colorScheme: colorScheme, fontScale: fontScale)
        var varsDict: [String: String] = [:]
        for (key, value) in pairs {
            varsDict[key] = LiveHtmlSecurityPolicy.sanitizeCSSValue(value)
        }
        let payload: [String: Any] = [
            "type": "goat/theme",
            "mode": modeName,
            "tokens": varsDict,
        ]
        let hostContextNotification: [String: Any] = [
            "jsonrpc": "2.0",
            "method": "ui/notifications/host-context-changed",
            "params": [
                "theme": modeName,
                "styles": ["variables": varsDict],
            ],
        ]
        let encodedPayload = LiveHtmlSecurityPolicy.serializeJSONLiteral(payload)
        let encodedHostContext = LiveHtmlSecurityPolicy.serializeJSONLiteral(hostContextNotification)

        return """
        (function(){
          var p=\(encodedPayload);
          var root=document.documentElement;
          if(root){
            var isDark=p.mode==="dark";
            root.classList.toggle("dark",isDark);
            root.classList.toggle("light",!isDark);
            root.setAttribute("data-theme",p.mode);
            root.style.colorScheme=p.mode;
            var tokens=p.tokens||{};
            var keys=Object.keys(tokens);
            for(var i=0;i<keys.length;i++){root.style.setProperty(keys[i],tokens[keys[i]]);}
          }
          if(typeof window.__goatVizApplyTheme==="function"){try{window.__goatVizApplyTheme(p);}catch(_e){}}
          try{window.postMessage(\(encodedHostContext),"*");}catch(_e){}
          try{window.dispatchEvent(new CustomEvent("themechange",{detail:p}));}catch(_e){}
        })();
        """
    }

    /// Generates a reload-free DOM reconciliation patch script for streaming HTML/SVG updates.
    /// Reconciles matching DOM nodes in place (preserving live `<input>`/`<textarea>`/`<select>` user state)
    /// and executes inline scripts strictly ONCE when `isFinal == true` (`data-goat-executed="1"`).
    public static func buildFragmentPatchScript(
        fragment: String,
        mode: LiveHtmlRenderMode,
        isFinal: Bool = true
    ) -> String {
        let chartNeeded = isFinal && mode != .svg && needsChartRuntime(fragment)
        let preprocessed = mode == .svg ? fragment : rewriteExternalChartScripts(fragment)
        let sanitized = LiveHtmlSecurityPolicy.sanitizeFragment(preprocessed, mode: mode, stripScripts: false)
        let wrapped = mode == .svg ? #"<div class="goat-svg-stage">"# + sanitized + "</div>" : sanitized
        let encodedHTML = LiveHtmlSecurityPolicy.serializeJSONLiteral(wrapped)
        let encodedChartRuntime = chartNeeded ? LiveHtmlSecurityPolicy.serializeJSONLiteral(offlineChartRuntimeScript) : "null"
        let activateScripts = (isFinal && mode != .svg) ? "true" : "false"
        let isFinalFlag = isFinal ? "true" : "false"
        return """
        (function(){
          var root=document.getElementById("goat-viz-root");
          if(!root)return;
          var isFinal=\(isFinalFlag);
          var chartRuntime=\(encodedChartRuntime);
          var tpl=document.createElement("template");
          tpl.innerHTML=\(encodedHTML);
          var scripts=[];
          var found=tpl.content.querySelectorAll("script");
          for(var i=0;i<found.length;i++){
            var sc=found[i];
            scripts.push({type:sc.type||"",text:sc.textContent||""});
            if(sc.parentNode)sc.parentNode.removeChild(sc);
          }
          function syncNode(cur,next){
            if(cur.nodeType!==next.nodeType)return false;
            if(cur.nodeType===3||cur.nodeType===8){
              if(cur.nodeValue!==next.nodeValue)cur.nodeValue=next.nodeValue;
              return true;
            }
            if(cur.nodeType!==1||cur.tagName!==next.tagName||cur.namespaceURI!==next.namespaceURI)return false;
            var cAttrs=Array.prototype.slice.call(cur.attributes||[]);
            for(var a=0;a<cAttrs.length;a++){
              var cname=cAttrs[a].name;
              if(cname==="data-goat-executed")continue;
              if(!next.hasAttribute(cname))cur.removeAttribute(cname);
            }
            var nAttrs=Array.prototype.slice.call(next.attributes||[]);
            for(var b=0;b<nAttrs.length;b++){
              var nname=nAttrs[b].name,nval=nAttrs[b].value;
              if(!isFinal&&nname.toLowerCase().indexOf("on")===0)continue;
              if(cur.getAttribute(nname)!==nval)cur.setAttribute(nname,nval);
            }
            syncChildren(cur,next);
            return true;
          }
          function syncChildren(target,source){
            var src=Array.prototype.slice.call(source.childNodes);
            var curKids=Array.prototype.slice.call(target.childNodes);
            for(var k=0;k<src.length;k++){
              var nextChild=src[k],curChild=curKids[k];
              if(!curChild){
                target.appendChild(nextChild);
              }else if(!syncNode(curChild,nextChild)){
                target.replaceChild(nextChild,curChild);
              }
            }
            while(target.childNodes.length>src.length){
              target.removeChild(target.lastChild);
            }
          }
          syncChildren(root,tpl.content);
          if(\(activateScripts)&&root.getAttribute("data-goat-executed")!=="1"){
            root.setAttribute("data-goat-executed","1");
            if(chartRuntime&&!document.getElementById("goat-viz-chart-runtime")){
              var rt=document.createElement("script");
              rt.id="goat-viz-chart-runtime";
              rt.textContent=chartRuntime;
              (document.head||root).appendChild(rt);
            }
            for(var j=0;j<scripts.length;j++){
              var en=scripts[j];
              if(en.type&&en.type!=="text/javascript"&&en.type!=="application/javascript"&&en.type!=="module")continue;
              var ex=document.createElement("script");
              if(en.type)ex.type=en.type;
              ex.textContent=en.text;
              root.appendChild(ex);
            }
          }
        })();
        """
    }

    /// Generates an MCP App JSON-RPC delivery script (tool result or host context update).
    public static func buildMcpAppDeliveryScript(jsonRPCObject: [String: Any]) -> String {
        let encoded = LiveHtmlSecurityPolicy.serializeJSONLiteral(jsonRPCObject)
        return """
        (function(){
          var msg=\(encoded);
          if(typeof window.__goatMcpAppReceive==="function"){window.__goatMcpAppReceive(msg);}
          else{window.postMessage(msg,"*");}
        })();
        """
    }
}

