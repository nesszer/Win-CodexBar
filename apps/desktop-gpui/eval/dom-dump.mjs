
const port=process.argv[2]||"9333", out=process.argv[3]||"dom.json";
const targets=await (await fetch("http://127.0.0.1:"+port+"/json")).json();
const t=targets.find(x=>x.type==="page" && /tray|index|localhost|tauri/.test(x.url) && !/settings|floatbar/.test(x.url)) ;
console.log(targets.map(x=>x.type+" "+x.url+" "+x.title).join("\n"));
const pages=targets.filter(x=>x.type==="page");
const results={};
for (const p of pages){
 const ws=new WebSocket(p.webSocketDebuggerUrl); await new Promise(r=>ws.onopen=r);
 let id=0; const call=(method,params)=>new Promise(res=>{const my=++id; ws.addEventListener("message",e=>{const m=JSON.parse(e.data); if(m.id===my) res(m)}); ws.send(JSON.stringify({id:my,method,params}))});
 const expr=`(()=>{const out=[];const keys=["display","fontFamily","fontSize","fontWeight","lineHeight","color","backgroundColor","borderRadius","borderTopWidth","borderTopColor","paddingTop","paddingLeft","gap","opacity","zoom","boxShadow"];
 for(const el of document.querySelectorAll("body *")){const r=el.getBoundingClientRect(); if(r.width<1||r.height<1) continue; const cs=getComputedStyle(el); if(cs.visibility==="hidden"||cs.display==="none") continue;
  const own=[...el.childNodes].filter(n=>n.nodeType===3).map(n=>n.textContent.trim()).join(" ").trim();
  const s={}; for(const k of keys) s[k]=cs[k];
  out.push({tag:el.tagName.toLowerCase(),cls:typeof el.className==="string"?el.className:"",x:Math.round(r.x*10)/10,y:Math.round(r.y*10)/10,w:Math.round(r.width*10)/10,h:Math.round(r.height*10)/10,text:own.slice(0,120),style:s});}
 return JSON.stringify({url:location.href,dpr:devicePixelRatio,vw:innerWidth,vh:innerHeight,theme:document.querySelector("[data-theme]")?.getAttribute("data-theme"),nodes:out});})()`;
 const r=await call("Runtime.evaluate",{expression:expr,returnByValue:true});
 results[p.url]=JSON.parse(r.result.result.value);
 ws.close();
}
(await import("node:fs")).writeFileSync(out, JSON.stringify(results,null,1));
console.log("pages", Object.keys(results).map(k=>k+" nodes="+results[k].nodes.length).join("; "));
