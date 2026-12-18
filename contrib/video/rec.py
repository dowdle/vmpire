#!/usr/bin/python3
"""Records scripted browser scenes as video frames.

python3 rec.py SCENES.json OUT_DIR

SCENES.json: [{"id": ..., "min": seconds (narration length), "do": [steps]}]
Steps:
  ["nav", url]                  go to a page (the pointer stays where it was)
  ["move", selector]            glide the pointer to an element
  ["click", selector]           glide there and click it
  ["type", selector, text]      click, then type the text a key at a time
                                ($NAME in it: that environment variable)
  ["scroll", selector|pixels]   smooth-scroll an element into view, or by pixels
  ["top"]                       smooth-scroll to the top
  ["wait", seconds]
  ["js", code]
  ["waitfor", selector, secs]   wait until an element exists
Writes OUT_DIR/frames/NNNNN.jpg, OUT_DIR/frames.json ([[file, t], ...]) and
OUT_DIR/scenes.json ([[id, start, end], ...]); times in seconds from the start.
"""
import asyncio, base64, json, os, subprocess, sys, time, urllib.request
import websockets

PORT = 9334
W, H, SCALE = 1600, 800, 1.2

FIND = r"""
window.__find = (sel) => {
  if (!sel.startsWith('text=')) return document.querySelector(sel);
  const want = sel.slice(5).trim();
  const tags = 'h1,h2,h3,a,button,summary,label,th,td,legend,strong';
  for (const root of [document.querySelector('main') || document.body, document.body])
    for (const e of root.querySelectorAll(tags))
      if (e.textContent.trim().startsWith(want) && e.getBoundingClientRect().width > 0) return e;
  return null;
};
"""

POINTER = r"""
(() => {
  if (document.getElementById('__ptr')) return;
  const p = document.createElement('div');
  p.id = '__ptr';
  p.innerHTML = '<svg width="28" height="28" viewBox="0 0 28 28"><path d="M3 2 L3 22 L8.5 17 L12.5 26 L16 24.5 L12 15.8 L19.5 15.8 Z" fill="#111" stroke="#fff" stroke-width="1.6" stroke-linejoin="round"/></svg>';
  p.style.cssText = 'position:fixed;left:0;top:0;z-index:2147483647;pointer-events:none;transition:transform 0.7s cubic-bezier(.4,.1,.2,1);will-change:transform';
  const r = document.createElement('div');
  r.id = '__ring';
  r.style.cssText = 'position:fixed;left:0;top:0;width:36px;height:36px;margin:-18px 0 0 -18px;border-radius:50%;border:3px solid rgba(124,58,237,.85);z-index:2147483646;pointer-events:none;opacity:0;transform:scale(.3)';
  document.documentElement.append(p, r);
})()
"""


async def main(scenes, out):
    os.makedirs(f"{out}/frames", exist_ok=True)
    prof = os.path.join(out, "chrome-prof")
    chrome = subprocess.Popen(
        ["google-chrome", "--headless=new", f"--remote-debugging-port={PORT}", "--ignore-certificate-errors",
         f"--user-data-dir={prof}", "--hide-scrollbars", f"--window-size={W},{H}", "about:blank"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    frames, marks = [], []
    t0 = None
    try:
        ws_url = None
        for _ in range(200):
            try:
                tabs = json.load(urllib.request.urlopen(f"http://127.0.0.1:{PORT}/json"))
                ws_url = [t for t in tabs if t["type"] == "page" and t["url"] == "about:blank"][0]["webSocketDebuggerUrl"]
                break
            except Exception:
                time.sleep(0.2)
        if not ws_url:
            raise SystemExit("Chrome did not start")
        async with websockets.connect(ws_url, max_size=None) as ws:
            n = 0
            waiting = {}

            async def reader():
                while True:
                    m = json.loads(await ws.recv())
                    if "id" in m and m["id"] in waiting:
                        waiting.pop(m["id"]).set_result(m)
                    elif m.get("method") == "Page.screencastFrame":
                        p = m["params"]
                        if t0 is not None:
                            f = f"{out}/frames/{len(frames):05d}.jpg"
                            open(f, "wb").write(base64.b64decode(p["data"]))
                            frames.append([os.path.basename(f), time.monotonic() - t0])
                        await ws.send(json.dumps({"id": 10**9 + len(frames), "method": "Page.screencastFrameAck",
                                                  "params": {"sessionId": p["sessionId"]}}))

            rd = asyncio.create_task(reader())

            async def call(method, **params):
                nonlocal n
                n += 1
                fut = asyncio.get_event_loop().create_future()
                waiting[n] = fut
                await ws.send(json.dumps({"id": n, "method": method, "params": params}))
                m = await fut
                if "error" in m:
                    raise RuntimeError(f"{method}: {m['error']}")
                return m["result"]

            async def js(code):
                r = await call("Runtime.evaluate", expression=code, awaitPromise=True, returnByValue=True)
                if "exceptionDetails" in r:
                    raise RuntimeError(f"js {code[:80]}: {r['exceptionDetails']}")
                return r["result"].get("value")

            await call("Page.enable")
            await call("Emulation.setDeviceMetricsOverride", width=W, height=H, deviceScaleFactor=SCALE, mobile=False)
            await call("Page.addScriptToEvaluateOnNewDocument", source="addEventListener('DOMContentLoaded',()=>{" + POINTER + "})")
            ptr = [W * 0.55, H * 0.55]

            async def place():
                await js(FIND)
                await js(POINTER)
                await js(f"(()=>{{const p=document.getElementById('__ptr');p.style.transition='none';p.style.transform='translate({ptr[0]}px,{ptr[1]}px)';p.offsetHeight;p.style.transition='';}})()")

            async def center(sel, tries=2):
                r = await js(f"(()=>{{const e=__find({json.dumps(sel)});if(!e)return null;"
                             f"const b=e.getBoundingClientRect();if({'true' if tries else 'false'}&&(b.bottom>innerHeight-40||b.top<60)&&!e.closest('header')){{e.scrollIntoView({{behavior:'smooth',block:'center'}});return 'scroll'}}"
                             f"return [b.left+Math.min(b.width/2,60),b.top+b.height/2]}})()")
                if r is None:
                    raise RuntimeError(f"no element {sel}")
                if r == "scroll":
                    await asyncio.sleep(0.9)
                    return await center(sel, tries - 1)
                return r

            async def glide(sel):
                x, y = await center(sel)
                await js(POINTER)
                await js(f"document.getElementById('__ptr').style.transform='translate({x}px,{y}px)'")
                ptr[:] = [x, y]
                await asyncio.sleep(0.8)
                return x, y

            async def ring(x, y):
                await js(f"(()=>{{const r=document.getElementById('__ring');r.style.left='{x}px';r.style.top='{y}px';"
                         f"r.animate([{{opacity:1,transform:'scale(.3)'}},{{opacity:0,transform:'scale(1.4)'}}],{{duration:450,easing:'ease-out'}})}})()")

            await call("Page.startScreencast", format="jpeg", quality=88, maxWidth=int(W * SCALE), maxHeight=int(H * SCALE), everyNthFrame=1)
            t0 = time.monotonic()
            for sc in scenes:
                start = time.monotonic() - t0
                print(f"{start:7.1f}  {sc['id']}", flush=True)
                for st in sc["do"]:
                    k = st[0]
                    if k == "nav":
                        await call("Page.navigate", url=st[1])
                        await asyncio.sleep(1.2)
                        await place()
                        await asyncio.sleep(0.4)
                    elif k == "move":
                        await glide(st[1])
                    elif k == "click":
                        x, y = await glide(st[1])
                        await ring(x, y)
                        await asyncio.sleep(0.15)
                        await js(f"__find({json.dumps(st[1])}).click()")
                        await asyncio.sleep(0.9)
                        await place()
                    elif k == "type":
                        x, y = await glide(st[1])
                        await ring(x, y)
                        await js(f"(()=>{{const e=__find({json.dumps(st[1])});e.focus();e.value=''}})()")
                        for ch in os.path.expandvars(st[2]):
                            await call("Input.insertText", text=ch)
                            await asyncio.sleep(0.06)
                        await asyncio.sleep(0.4)
                    elif k == "scroll":
                        if isinstance(st[1], (int, float)):
                            await js(f"scrollBy({{top:{st[1]},behavior:'smooth'}})")
                        else:
                            await js(f"(()=>{{const e=__find({json.dumps(st[1])});const y=e.getBoundingClientRect().top+scrollY-90;scrollTo({{top:y,behavior:'smooth'}})}})()")
                        await asyncio.sleep(1.4)
                    elif k == "top":
                        await js("scrollTo({top:0,behavior:'smooth'})")
                        await asyncio.sleep(1.2)
                    elif k == "wait":
                        await asyncio.sleep(st[1])
                    elif k == "js":
                        await js(st[1])
                    elif k == "waitfor":
                        for _ in range(int(st[2] * 4)):
                            await js(FIND)
                            if await js(f"!!__find({json.dumps(st[1])})"):
                                break
                            await asyncio.sleep(0.25)
                        else:
                            raise RuntimeError(f"never appeared: {st[1]}")
                left = sc.get("min", 0) - (time.monotonic() - t0 - start)
                if left > 0:
                    await asyncio.sleep(left)
                marks.append([sc["id"], start, time.monotonic() - t0])
            # a last frame, so the end has one
            await js("document.body.style.outline='0px solid transparent'")
            await asyncio.sleep(0.5)
            await call("Page.stopScreencast")
            rd.cancel()
    finally:
        chrome.terminate()
        json.dump(frames, open(f"{out}/frames.json", "w"))
        json.dump(marks, open(f"{out}/scenes.json", "w"), indent=1)
        print(f"{len(frames)} frames, {marks[-1][2] if marks else 0:.1f} s")


asyncio.run(main(json.load(open(sys.argv[1])), sys.argv[2]))
