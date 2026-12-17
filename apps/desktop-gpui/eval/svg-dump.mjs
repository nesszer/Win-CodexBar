const targets=await (await fetch("http://127.0.0.1:9333/json")).json();
const p=targets.find(x=>x.url.includes("window=flyout"));
const ws=new WebSocket(p.webSocketDebuggerUrl); await new Promise(r=>ws.onopen=r);
const expr=`JSON.stringify([...document.querySelectorAll("svg *, svg")].map(e=>{const r=e.getBoundingClientRect();const a={};for(const at of e.attributes)a[at.name]=at.value.slice(0,400);const cs=getComputedStyle(e);return {tag:e.tagName,x:r.x,y:r.y,w:r.width,h:r.height,a,fill:cs.fill,stroke:cs.stroke,op:cs.opacity}}).concat([...document.querySelectorAll(".menu-surface")].map(e=>{const cs=getComputedStyle(e);return {tag:"surface",border:cs.border,shadow:cs.boxShadow,outline:cs.outline}})))`;
ws.onmessage=e=>{const m=JSON.parse(e.data); console.log(m.result.result.value); ws.close();};
ws.send(JSON.stringify({id:1,method:"Runtime.evaluate",params:{expression:expr,returnByValue:true}}));
