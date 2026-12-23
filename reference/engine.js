
/* GOAT head in 3D: features lie on a ball, horns and ears are solids fixed to it. At rest it draws the app's own art. */
var CX=12,CY=13,RX=6.5,RY=7.1,D2=Math.PI/180,NP=44;
function clamp(v,a,b){return v<a?a:v>b?b:v}
var probe=document.createElementNS("http://www.w3.org/2000/svg","path");
function sample(d,n){probe.setAttribute("d",d);var L=probe.getTotalLength(),o=[],i,p;for(i=0;i<n;i++){p=probe.getPointAtLength(L*i/n);o.push([p.x,p.y])}return o}
function thick(d,w){probe.setAttribute("d",d);var L=probe.getTotalLength(),m=14,c=[],i,p,a=[],b=[],e;for(i=0;i<=m;i++){p=probe.getPointAtLength(L*i/m);c.push([p.x,p.y])}
  function nr(i){var q=c[Math.max(0,i-1)],r=c[Math.min(m,i+1)],x=r[0]-q[0],y=r[1]-q[1],l=Math.hypot(x,y)||1;return [-y/l*w,x/l*w]}
  for(i=0;i<=m;i++){e=nr(i);a.push([c[i][0]+e[0],c[i][1]+e[1]]);b.push([c[i][0]-e[0],c[i][1]-e[1]])}
  function cap(k,s){var n=nr(k),o=[],j,t;for(j=1;j<7;j++){t=Math.PI*j/7;o.push([c[k][0]+s*(n[0]*Math.cos(t)+n[1]*Math.sin(t)),c[k][1]+s*(n[1]*Math.cos(t)-n[0]*Math.sin(t))])}return o}
  return a.concat(cap(m,1),b.reverse(),cap(0,-1))}
var FACE={};
Object.keys(F.art).forEach(function(s){var A=F.art[s];function eye(o,cx){var f=o.fill?sample(o.fill,NP):null,p=f||thick(o.stroke,.675),x=0,y=0;p.forEach(function(q){x+=q[0]/p.length;y+=q[1]/p.length});
    var r=0,k=null;if(f){r=s==="idle"||s==="waiting"?1.42:1.24;var a0=Math.atan2(p[0][1]-y,p[0][0]-x);k=p.map(function(q,i){var t=a0+2*Math.PI*i/NP;return [x+r*.9*Math.cos(t),y+r*Math.sin(t)]})}
    return {p:p,k:k,x:x,y:y}}
  FACE[s]={l:eye(A.left,8.9),r:eye(A.right,15.1),m:A.accent?thick(A.accent,.525):null,z:A.sleepMark}});
/* parts: flat outline from the app's art plus spheres that keep a thickness when seen edge on */
function part(d,zs,balls){return {p:sample(d,40).map(function(q){return [(q[0]-CX)/RX,(CY-q[1])/RY,zs]}),b:balls.map(function(q){return [(q[0]-CX)/RX,(CY-q[1])/RY,zs,q[2]]})}}
var EARL="M6.2 10.4 C5.7 11.2 4.9 12.1 4 12.4 C3.5 12.55 2.95 12.4 2.75 11.9 C2.55 11.4 2.75 10.6 3.1 10 C3.7 9 4.9 8.1 6 7.6 C6.8 7.25 7.6 7.05 8.6 7.1 Z",HORNL="M8.3 7.8 C8.1 6.2 8.3 4.7 9 3.6 C9.8 4.5 10.5 5.6 10.9 6.9 Z";
function flip(d){return d.replace(/(-?[\d.]+) (-?[\d.]+)/g,function(m,x,y){return (24-x).toFixed(3)+" "+y})}
var PARTS=[{s:-1,ear:1,g:part(EARL,-.1,[[7,8.9,1.2],[5.4,9.8,1.25],[4,11.2,.95]]),at:[(6.9-CX)/RX,(CY-8.9)/RY]},{s:1,ear:1,g:part(flip(EARL),-.1,[[17,8.9,1.2],[18.6,9.8,1.25],[20,11.2,.95]]),at:[(17.1-CX)/RX,(CY-8.9)/RY]},
  {s:-1,g:part(HORNL,.04,[[8.7,8.2,.9],[9.5,7.1,1.05],[9.3,5.6,.6],[9.05,4.1,.16]])},{s:1,g:part(flip(HORNL),.04,[[15.3,8.2,.9],[14.5,7.1,1.05],[14.7,5.6,.6],[14.95,4.1,.16]])}];
function hull(P){P.sort(function(a,b){return a[0]-b[0]||a[1]-b[1]});function h(Q){var o=[];Q.forEach(function(p){while(o.length>1){var a=o[o.length-2],b=o[o.length-1];if((b[0]-a[0])*(p[1]-a[1])-(b[1]-a[1])*(p[0]-a[0])<=0)o.pop();else break}o.push(p)});o.pop();return o}return h(P).concat(h(P.slice().reverse()))}
function pathOf(P){var s="M",i;for(i=0;i<P.length;i++)s+=(i?"L":"")+P[i][0].toFixed(2)+" "+P[i][1].toFixed(2);return s+"Z"}
function turn(yaw,pit){var a=yaw*D2,b=pit*D2,ca=Math.cos(a),sa=Math.sin(a),cb=Math.cos(b),sb=Math.sin(b);return function(x,y,z){var y1=y*cb+z*sb,z1=-y*sb+z*cb;return [x*ca+z1*sa,y1,-x*sa+z1*ca]}}
var uid=0;
function draw(svg){var id="g"+uid++;svg.innerHTML='<defs><radialGradient id="'+id+'" gradientUnits="userSpaceOnUse" cx="0" cy="0" r="1" fx="-.03" fy="-.06" gradientTransform="translate(9.75 8.55) scale(12.7 11.2)"><stop offset="0" style="stop-color:var(--h0)"/><stop offset=".48" style="stop-color:var(--h1)"/><stop offset="1" style="stop-color:var(--h2)"/></radialGradient></defs><g fill="url(#'+id+')"><path/><path/><path style="fill:var(--e)"/><path/><path style="fill:var(--near)"/></g><g></g>';
  var g=svg.children[1];return {svg:svg,g:g,back:g.children[0],body:g.children[1],ink:g.children[2],front:g.children[3],near:g.children[4],z:svg.children[2],n:-1}}
/* o: gy gp gaze | hy hp head | roll tx ty sq zoom | open circ lead | flapL flapR | face */
function render(d,o){var H=turn(o.hy,o.hp),G=turn(o.gy,o.gp),pr=o.hp*D2,ry=Math.sqrt(Math.pow(RY*Math.cos(pr),2)+Math.pow(RX*Math.sin(pr),2)),back="",front="",ink="",near="",nw=0,i;
  for(i=0;i<4;i++){var Q=PARTS[i],w=0,f=0,pts;if(Q.ear){f=(Q.s<0?o.flapL:o.flapR)*D2*Q.s}
    var mv=function(v){var x=v[0],y=v[1];if(Q.ear){var a=(x-Q.at[0])*RX,u=f*clamp(Q.s*a/1.6,0,1),c=Math.cos(u),s=Math.sin(u),b=(y-Q.at[1])*RY;x=Q.at[0]+(a*c-b*s)/RX;y=Q.at[1]+(a*s+b*c)/RY}var r=H(x,y,v[2]);w+=r[2];return [CX+RX*r[0],CY-ry*r[1]]};
    pts=[];Q.g.b.forEach(function(v){var p=mv(v),j;for(j=0;j<14;j++)pts.push([p[0]+v[3]*Math.cos(j*Math.PI/7),p[1]+v[3]*Math.sin(j*Math.PI/7)])});w/=Q.g.b.length;var wz=w,str=solid(hull(pts))+solid(Q.g.p.map(mv));w=wz;if(w<-.02)back+=str;else front+=str;if(w>.22){near+=str;nw=Math.max(nw,w)}}
  var fc=FACE[o.face],lead=clamp(o.gy/17,-1,1)*o.circ;
  function lay(P,ex,ey,k){var out=[],vis=0;P.forEach(function(q){var x=(q[0]-CX)/RX,y=(CY-q[1])/RY,z=Math.sqrt(Math.max(0,1-x*x-y*y)),r=G(x,y,z);if(r[2]>0){vis=1;out.push([CX+RX*r[0],CY-ry*r[1]])}else{var l=Math.hypot(r[0],r[1])||1;out.push([CX+RX*r[0]/l,CY-ry*r[1]/l])}});return vis?pathOf(out):""}
  [["l",-1],["r",1]].forEach(function(e){var E=fc[e[0]],g=1+o.lead*Math.max(0,e[1]*lead),k=E.k?o.circ:0;ink+=lay(E.p.map(function(q,i){var x=q[0],y=q[1];if(k){x+=(E.k[i][0]-x)*k;y+=(E.k[i][1]-y)*k}return [E.x+(x-E.x)*(E.k?g:1),E.y+(y-E.y)*(E.k?g:1)*o.open]}))});
  if(fc.m)ink+=lay(fc.m.map(function(q){return [q[0],16.1+(q[1]-16.1)*(.35+.65*o.open)]}));
  d.back.setAttribute("d",back||"M0 0");d.front.setAttribute("d",front||"M0 0");d.near.setAttribute("d",near||"M0 0");d.near.style.opacity=clamp((nw-.22)*2.2,0,.9);d.ink.setAttribute("d",ink||"M0 0");
  d.body.setAttribute("d","M"+(CX-RX)+" "+CY+"A"+RX+" "+ry.toFixed(3)+" 0 1 1 "+(CX+RX)+" "+CY+"A"+RX+" "+ry.toFixed(3)+" 0 1 1 "+(CX-RX)+" "+CY+"Z");
  var sx=1-(o.sq-1)*.75;d.g.setAttribute("transform","translate("+(12+o.tx).toFixed(3)+" "+(20+o.ty).toFixed(3)+") scale("+(sx*o.zoom).toFixed(4)+" "+(o.sq*o.zoom).toFixed(4)+") translate(-12 -20) rotate("+o.roll.toFixed(2)+" 12 14)");
  var n=fc.z?3:0;if(d.n!==n){d.n=n;d.z.innerHTML=new Array(n+1).join('<path d="'+F.z+'" fill="none" stroke-width="1" stroke-linecap="round" stroke-linejoin="round" style="stroke:var(--h1)"/>')}}
function solid(P){var a=0,i,q;for(i=0;i<P.length;i++){q=P[(i+1)%P.length];a+=P[i][0]*q[1]-q[0]*P[i][1]}if(a<0)P.reverse();return pathOf(P)}
var REST={gy:0,gp:0,hy:0,hp:0,roll:0,tx:0,ty:0,sq:1,zoom:1,open:1,circ:0,lead:0,flapL:0,flapR:0};

/* moves: keyframes in seconds, eased between keys, added on top of whatever the face is doing */
var MOVES={
  spin:{n:"한 바퀴",len:1.2,yaw:[0,0,.2,-20,.82,374,1.2,360],ty:[0,0,.2,.35,.5,-1.1,.85,.2,1.1,0],sq:[0,1,.2,.95,.5,1.03,.86,.96,1.15,1],blink:[.12]},
  flip:{n:"공중제비",len:1.3,pitch:[0,0,.24,12,.88,-368,1.3,-360],ty:[0,0,.24,.5,.56,-4.2,.88,.35,1.1,0],sq:[0,1,.24,.9,.42,1.06,.7,1,.9,.9,1.05,1.03,1.25,1]},
  butt:{n:"들이받기",len:1.25,pitch:[0,0,.34,14,.5,15,.62,-33,.76,-29,1.2,0],zoom:[0,1,.34,.9,.5,.88,.62,1.2,.78,1.13,1.2,1],ty:[0,0,.34,-.3,.62,1,1.15,0],roll:[0,0,.62,0,.69,3,.76,-2.5,.84,1.5,.95,0],circ:[0,0,.3,1,1,1,1.2,0]},
  look:{n:"살피기",len:2.7,gaze:[[.32,-19,2],[1.2,19,3],[2.15,0,0]],circ:[0,0,.28,1,2.25,1,2.6,0]},
  nod:{n:"끄덕",len:.8,pitch:[0,0,.16,-22,.32,3,.48,-14,.8,0],ty:[0,0,.16,.4,.32,0,.48,.25,.8,0]},
  shake:{n:"도리도리",len:1,yaw:[0,0,.14,-26,.32,25,.5,-17,.68,10,.84,-3,1,0],blink:[.05]},
  hop:{n:"폴짝",len:.85,ty:[0,0,.13,.35,.36,-3.1,.58,.3,.85,0],sq:[0,1,.13,.89,.28,1.07,.58,.89,.7,1.03,.85,1],pitch:[0,0,.3,9,.58,-7,.85,0]},
  flick:{n:"귀 털기",len:.7,roll:[0,0,.1,-7,.2,7,.3,-6,.4,5,.5,-2,.7,0],flick:1,blink:[.02]}
};
function kf(K,t){if(!K)return null;for(var i=2;i<K.length;i+=2)if(t<=K[i]){var q=(t-K[i-2])/(K[i]-K[i-2]);q=clamp(q,0,1);q=q*q*(3-2*q);return K[i-1]+(K[i+1]-K[i-1])*q}return K[K.length-1]}
function Sp(x){this.x=this.t=x;this.v=0}
Sp.prototype.go=function(w,z,h){this.v+=(-2*z*w*this.v-w*w*(this.x-this.t))*h;this.x+=this.v*h};
var P={lead:.4,bounce:.45,lag:200},BL=[0,1,.07,.07,.105,.07,.19,1.07,.32,1];
/* each state draws from a shuffled bag so the same thing never happens twice in a row */
var BAG={idle:["glance","glance","up","look","flick"],working:["dart","dart","look","tilt","flip","spin"],waiting:["call","call2"],sleeping:["breath","breath","flick"]};
function Bot(seed){this.seed=seed;this.reset("idle")}
Bot.prototype={
  rnd:function(a,b){this.seed=(this.seed*16807)%2147483647;return a+(b-a)*this.seed/2147483647},
  reset:function(s){var t=this;["gy","gp","hy","hp","roll","tx","ty","fl","fr","dy","dp"].forEach(function(k){t[k]=new Sp(0)});this.sq=new Sp(1);this.c=new Sp(0);this.T=0;this.bl=-1;this.sw=-1;this.mv=[];this.face=s;this.aim=null;this.hover=0;this.held=0;this.auto=1;this.enter(s)},
  enter:function(s){this.s=s;this.t0=this.T;this.q=[];this.bag=[];this.nx=this.T+(s==="idle"?.9:.25);this.nb=this.T+this.rnd(1.2,2.4);this.line=0;this.tilt=0;this.wc=0;this.gy.t=this.gp.t=0;if(this.auto){if(s==="finished"){this.play("hop",.12);this.play("spin",1.15)}if(s==="waiting")this.play("hop",.1)}},
  to:function(s){this.mv=[];this.sw=this.T;this.enter(s)},
  at:function(d,y,p,c){this.q.push([this.T+d,y,p,c])},
  play:function(k,d){var m=MOVES[k],t=this;this.mv.push({m:m,t:this.T+(d||0)});if(m.gaze)m.gaze.forEach(function(g){t.at((d||0)+g[0],g[1],g[2])});(m.blink||[]).forEach(function(b){t.q.push([t.T+(d||0)+b,"b"])});this.q.sort(function(a,b){return a[0]-b[0]});if(m.flick)this.q.push([this.T+(d||0),"f"]);return (d||0)+m.len},
  blink:function(){if(this.bl<0)this.bl=this.T},
  draw1:function(s){var B=BAG[s];if(!this.bag.length){var b=B.slice(),i,j,t;for(i=b.length-1;i>0;i--){j=Math.floor(this.rnd(0,i+.999));t=b[i];b[i]=b[j];b[j]=t}if(b[b.length-1]===this.last)b.unshift(b.pop());this.bag=b}return this.last=this.bag.pop()},
  think:function(){var T=this.T,s=this.s,t=this,sd=this.rnd(0,1)<.5?-1:1;
    this.q=this.q.filter(function(o){if(o[0]>T)return true;if(o[1]==="b")t.blink();else if(o[1]==="f"){t.fl.v+=520;t.fr.v-=430}else if(o[1]==="t")t.tilt=o[2];else{if(Math.abs(o[1]-t.gy.t)>34)t.blink();t.gy.t=o[1];t.gp.t=o[2];if(o[3]!==undefined)t.wc=o[3]}return false});
    if(!this.auto||T<this.nx||this.mv.length)return;var len=1,k;
    if(BAG[s]){k=this.draw1(s);
      if(k==="glance"){this.at(0,sd*this.rnd(10,17),this.rnd(-4,5));len=this.rnd(.7,1.1);this.at(len,0,0)}
      else if(k==="up"){this.at(0,sd*13,15);this.q.push([T,"t",sd*7]);this.at(1.2,0,0);this.q.push([T+1.2,"t",0]);len=1.4}
      else if(k==="dart"){this.at(0,sd*this.rnd(6,16),this.rnd(-13,-5));this.at(.45,-sd*this.rnd(4,14),this.rnd(-13,-5));this.at(1,0,-6);len=1.2}
      else if(k==="tilt"){this.at(0,sd*20,13,1);this.q.push([T,"t",sd*11]);this.at(1.3,-sd*8,-6,0);this.q.push([T+1.3,"t",0]);len=1.7}
      else if(k==="call"||k==="call2"){this.q.push([T,"t",k==="call"?9:-9]);if(k==="call2")this.play("nod",.9);else this.play("hop",1.1);len=2.2}
      else if(k==="breath")len=2.4;
      else len=this.play(k);
      this.nx=T+len+(s==="idle"?this.rnd(1.1,2.4):s==="waiting"?1.1:this.rnd(.25,.7))}
    else if(s==="reading"){for(var i=0;i<4;i++)this.at(i*.26,-19+12.6*i,-9-2.5*this.line);this.line=(this.line+1)%3;this.nx=T+1.16}
    else if(s==="failed"){if(!this.line++){this.at(0,0,-17);this.at(.5,-13,-18);this.at(.8,11,-18);this.at(1.1,0,-19)}this.nx=T+99}
    else this.nx=T+99},
  step:function(h){this.T+=h;var T=this.T,s=this.s,b=P.bounce,W=2*Math.PI,t=this;this.think();
    if(T>=this.nb&&s!=="sleeping"&&s!=="finished"&&s!=="failed"){this.blink();this.nb=T+(this.rnd(0,1)<.14?.36:this.rnd(2.6,5.4))}
    var gy=this.gy.t,gp=this.gp.t,k=[gy,gp];if(this.aim&&T<this.aim[2]&&s!=="sleeping"){gy=this.aim[0];gp=this.aim[1]}
    this.mv=this.mv.filter(function(m){return T-m.t<m.m.len});
    var roll=gy*.16+this.tilt,ty=0,sq=1,c=this.wc||(this.hover&&s!=="sleeping"?1:0);
    if(s==="idle"){ty=-.12*(1-Math.cos(W*T/3.4));sq=1+.012*Math.sin(W*T/3.4)}
    if(s==="working"){ty=.1+.14*Math.sin(W*1.1*T);sq=1-.01*Math.sin(W*1.1*T)}
    if(s==="failed"){ty=.5;roll+=3;sq=.985}
    if(s==="sleeping"){gp=-13+3*Math.sin(W*T/4.8);roll=5;ty=.4+.15*Math.sin(W*T/4.8);sq=1+.026*Math.sin(W*T/4.8)}
    this.mv.forEach(function(m){var v=T>=m.t?kf(m.m.circ,T-m.t):null;if(v)c=Math.max(c,v)});
    var w=2000/P.lag,z=1-.42*b,n=Math.max(1,Math.ceil(h*240)),e=h/n,i,A=this.add(),av=(A.ty-(this.pa||0))/Math.max(h,.001),yv=(A.yaw-(this.py||0))/Math.max(h,.001);this.pa=A.ty;this.py=A.yaw;if(Math.abs(yv)>4000)yv=0;
    this.roll.t=roll;this.ty.t=ty;this.sq.t=sq;this.tx.t=gy*.018;this.c.t=c;var fl=clamp(av*1.6,-26,34)+clamp(Math.abs(yv+this.dy.v)*.035,0,34)-(s==="failed"?16:s==="sleeping"?12:0);this.fl.t=fl+this.gy.v*.05;this.fr.t=fl-this.gy.v*.05;
    var g0=this.gy.t,g1=this.gp.t;this.gy.t=gy;this.gp.t=gp;this.hy.t=gy*.82;this.hp.t=gp*.85;
    for(i=0;i<n;i++){this.gy.go(21,1-.5*b,e);this.gp.go(20,1-.4*b,e);this.hy.go(w,z,e);this.hp.go(w,z,e);this.roll.go(w,z,e);this.tx.go(w,1,e);this.ty.go(16,z,e);this.sq.go(26,1-.6*b,e);this.c.go(20,1,e);this.fl.go(19,.34,e);this.fr.go(17.5,.34,e);if(!this.held){this.dy.go(9,.62,e);this.dp.go(10,.62,e)}}
    this.gy.t=g0;this.gp.t=g1},
  add:function(){var T=this.T,o={yaw:0,pitch:0,roll:0,ty:0,sq:1,zoom:1};this.mv.forEach(function(m){var t=T-m.t;if(t<0)return;["yaw","pitch","roll","ty"].forEach(function(k){o[k]+=kf(m.m[k],t)||0});["sq","zoom"].forEach(function(k){var v=kf(m.m[k],t);if(v!==null)o[k]*=v})});return o},
  read:function(){var T=this.T,o=1,a=this.add(),m;if(this.bl>=0){m=T-this.bl;if(m>.32)this.bl=-1;else o=kf(BL,m)}
    if(this.sw>=0){m=T-this.sw;if(m>.32)this.sw=-1;else o=m>.085?kf(BL,m):Math.min(o,kf(BL,m));if(m>.08)this.face=this.s}
    var y=a.yaw+this.dy.x,p=a.pitch+this.dp.x;return {gy:this.gy.x+y,gp:this.gp.x+p,hy:this.hy.x+y,hp:this.hp.x+p,roll:this.roll.x+a.roll,tx:this.tx.x,ty:this.ty.x+a.ty,sq:this.sq.x*a.sq,zoom:a.zoom,open:o,circ:clamp(this.c.x,0,1.1),lead:P.lead,flapL:clamp(this.fl.x,-30,46),flapR:clamp(this.fr.x,-30,46),face:this.face,g0:this.gy.x}}
};

