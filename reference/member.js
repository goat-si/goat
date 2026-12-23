
/* member bots: one outline, inflated. Turning squeezes it to its depth and swaps sides behind; eyes ride an ellipsoid fitted to the eye row. */
var NR=96,DEPTH=.8;
function rig(sh){var P=sample(sh.body,480).map(function(p){return [2+p[0]/2,2+p[1]/2]}),x0=99,x1=-99,y0=99,y1=-99;P.forEach(function(p){x0=Math.min(x0,p[0]);x1=Math.max(x1,p[0]);y0=Math.min(y0,p[1]);y1=Math.max(y1,p[1])});
  var ex=sh.eyes.map(function(e){return [2+(+e.x+1.6)/2,2+(+e.y+3.3)/2]}),cx=(x0+x1)/2,cy=(y0+y1)/2,ew=99;
  for(var y=ex[0][1]-1.4;y<=ex[0][1]+1.4;y+=.2){var a=99,b=-99;P.forEach(function(p){if(Math.abs(p[1]-y)<.16){a=Math.min(a,p[0]);b=Math.max(b,p[0])}});if(b>a)ew=Math.min(ew,(b-a)/2)}
  /* resample by angle so left and right, top and bottom have partners */
  var O=[],i,j;for(i=0;i<NR;i++){var t=2*Math.PI*i/NR,best=0;for(j=0;j<P.length;j++){var p=P[j],q=P[(j+1)%P.length],dx=Math.cos(t),dy=Math.sin(t),ax=p[0]-cx,ay=p[1]-cy,bx=q[0]-cx,by=q[1]-cy,d=(bx-ax)*dy-(by-ay)*dx;if(Math.abs(d)<1e-9)continue;var u=(ay*dx-ax*dy)/d;if(u<0||u>1)continue;var r=(ax+(bx-ax)*u)*dx+(ay+(by-ay)*u)*dy;if(r>best)best=r}O.push(best)}
  return {src:P,O:O,cx:cx,cy:cy,eyes:ex,sx:(ex[0][0]+ex[1][0])/2,sy:ex[0][1]+.35,rx:ew*.97,ry:Math.min(ew*1.08,(y1-y0)/2*.92),bot:y1}}
function renderMember(d,o,R,hex){var a=o.hy*D2,b=o.hp*D2,ca=Math.cos(a),sa=Math.sin(a),cb=Math.cos(b),sb=Math.sin(b),kx=Math.sqrt(ca*ca+DEPTH*DEPTH*sa*sa),ky=Math.sqrt(cb*cb+DEPTH*DEPTH*sb*sb),mx=(1-ca)/2,my=(1-cb)/2,pts=[],i;
  for(i=0;i<NR;i++){var t=2*Math.PI*i/NR,h=NR/2,l=(NR+h-i)%NR,v=(NR-i)%NR,w=(i+h)%NR,r=(R.O[i]*(1-mx)+R.O[l]*mx)*(1-my)+(R.O[v]*(1-mx)+R.O[w]*mx)*my;pts.push([R.cx+r*Math.cos(t)*kx,R.cy+r*Math.sin(t)*ky])}
  var G=turn(o.gy,o.gp),fc=FACE[o.face],lead=clamp(o.gy/17,-1,1)*o.circ,ink="",S=.89;
  function lay(P){var vis=0,out=P.map(function(q){var x=(q[0]-R.sx)/R.rx,y=(R.sy-q[1])/R.ry,z=Math.sqrt(Math.max(0,1-x*x-y*y)),r=G(x,y,z),l=1;if(r[2]>0)vis=1;else l=Math.hypot(r[0],r[1])||1;return [R.cx+(R.sx-R.cx)*ca+R.rx*r[0]/l*kx/Math.max(kx,.001),R.sy-R.ry*r[1]/l]});return vis?pathOf(out):""}
  [["l",-1,0],["r",1,1]].forEach(function(e){var E=fc[e[0]],g=(1+o.lead*Math.max(0,e[1]*lead))*S,k=E.k?o.circ:0,c=R.eyes[e[2]];ink+=lay(E.p.map(function(q,i){var x=q[0]-E.x,y=q[1]-E.y;if(k){x+=(E.k[i][0]-E.x-x)*k;y+=(E.k[i][1]-E.y-y)*k}return [c[0]+x*(E.k?g:S),c[1]+(E.y-12.4)*S+y*(E.k?g:S)*o.open]}))});
  if(fc.m)ink+=lay(fc.m.map(function(q){return [R.sx+(q[0]-12)*.8,R.eyes[0][1]+(16.1-12.4)*.86+(q[1]-16.1)*.8*(.35+.65*o.open)]}));
  d.back.setAttribute("d","M0 0");d.front.setAttribute("d","M0 0");d.near.setAttribute("d","M0 0");d.body.setAttribute("d",pathOf(pts));d.body.setAttribute("fill",hex);d.ink.setAttribute("d",ink||"M0 0");
  var sx=1-(o.sq-1)*.75,B=R.bot;d.g.setAttribute("transform","translate("+(12+o.tx).toFixed(3)+" "+(B+o.ty).toFixed(3)+") scale("+(sx*o.zoom).toFixed(4)+" "+(o.sq*o.zoom).toFixed(4)+") translate(-12 "+(-B)+") rotate("+o.roll.toFixed(2)+" "+R.cx+" "+R.cy+")")}

