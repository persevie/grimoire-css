import assert from 'node:assert/strict';

export const brands = { base: '#245c46', changed: '#713f64' };
const rgb = hex => hex.slice(1).match(/../g).map(c => parseInt(c, 16));
const mix = (a, b, p) => a.map((v, i) => v * p + b[i] * (1 - p));
// Independent CSS Color HSL conversion; expectations never read candidate CSS.
function hslChange(hex, ds, dl) {
  const channels = rgb(hex).map(c => c / 255);
  const high = Math.max(...channels), low = Math.min(...channels), d = high - low;
  let light = (high + low) / 2;
  let sat = d === 0 ? 0 : d / (1 - Math.abs(2 * light - 1));
  let hue = d === 0 ? 0 : high === channels[0] ? ((channels[1] - channels[2]) / d) % 6 : high === channels[1] ? (channels[2] - channels[0]) / d + 2 : (channels[0] - channels[1]) / d + 4;
  hue = (hue * 60 + 360) % 360;
  sat = Math.max(0, Math.min(1, sat + ds));
  light = Math.max(0, Math.min(1, light + dl));
  const c = (1 - Math.abs(2 * light - 1)) * sat, x = c * (1 - Math.abs((hue / 60) % 2 - 1)), m = light - c / 2;
  const values = hue < 60 ? [c,x,0] : hue < 120 ? [x,c,0] : hue < 180 ? [0,c,x] : hue < 240 ? [0,x,c] : hue < 300 ? [x,0,c] : [c,0,x];
  return values.map(v => (v + m) * 255);
}
const near = (a,b,id,tolerance=.1) => assert(Math.abs(a-b)<=tolerance, `${id}: ${a} != ${b}`);
const colorNear = (a,b,id) => b.forEach((c,i)=>near(a[i],c,id,1.01));
export async function css(locator, property) {
  return locator.evaluate((el,p)=>getComputedStyle(el).getPropertyValue(p),property);
}
export async function color(locator, property) {
  return locator.evaluate((el,p)=>{
    const canvas=document.createElement('canvas');canvas.width=canvas.height=1;
    const ctx=canvas.getContext('2d',{willReadFrequently:true});
    ctx.fillStyle=getComputedStyle(el).getPropertyValue(p);ctx.fillRect(0,0,1,1);
    return [...ctx.getImageData(0,0,1,1).data];
  },property);
}
function contrast(a,b) {
  const lum=rgb=>rgb.slice(0,3).map(c=>c/255).map(c=>c<=.04045?c/12.92:((c+.055)/1.055)**2.4).reduce((s,c,i)=>s+c*[.2126,.7152,.0722][i],0);
  const [lo,hi]=[lum(a),lum(b)].sort((a,b)=>a-b);return (hi+.05)/(lo+.05);
}
assert.equal(contrast([0,0,0,255],[255,255,255,255]),21);
export async function checkColors(page, variant, theme) {
  const brand=rgb(brands[variant]), white=[255,255,255], night=rgb('#101a17');
  const dark=theme==='dark';
  colorNear(await color(page.locator('#room'),'background-color'),mix(brand,dark?night:white,dark?.18:.06),'brand colors: surface');
  const selected=page.locator('[data-slot][aria-pressed=true]');
  colorNear(await color(selected,'background-color'),mix(brand,dark?night:white,dark?.45:.12),'brand colors: selected');
  colorNear(await color(selected,'color'),dark?hslChange(brands[variant],0,.45):brand,'brand colors: selected text');
  colorNear(await color(page.locator('[data-slot="13:00"]'),'border-top-color'),mix(brand,white,dark?.65:.32),'brand colors: edge');
  colorNear(await color(page.locator('[data-slot="17:00"]'),'border-top-color'),hslChange(brands[variant],-.25,0),'brand colors: disabled edge');
  colorNear(await color(page.locator('#confirm'),'background-color'),brand,'brand colors: primary');
  assert(contrast(await color(page.locator('#confirm'),'color'),brand)>=4.5,'contrast: primary contrast');
  assert(contrast(await color(selected,'color'),await color(selected,'background-color'))>=4.5,'contrast: selected contrast');
  for (const selector of ['body','#note','#room']) {
    assert(contrast(await color(page.locator(selector),'color'),await color(page.locator(selector),'background-color'))>=4.5,'contrast: body contrast');
  }
  colorNear(await color(page.locator('#availability'),'background-color'),rgb(dark?'#1a3c29':'#e8f4eb'),'contrast: semantic stable');
  const shadow=await css(page.locator('#room'),'box-shadow');
  assert(shadow.includes('12px') && shadow.includes('48px'),'brand colors: real shadow consumer');
  // Resolve the generated/runtime custom color in the browser, independently of serialization.
  const shadowChannels=await page.locator('#room').evaluate(el=>{
    const marker=document.createElement('span');marker.style.color='var(--shadow)';el.append(marker);
    const v=getComputedStyle(marker).color;marker.remove();
    const c=document.createElement('canvas');c.width=c.height=1;const ctx=c.getContext('2d');ctx.fillStyle=v;ctx.fillRect(0,0,1,1);return [...ctx.getImageData(0,0,1,1).data];
  });
  near(shadowChannels[3],Math.round(.12*255),'brand colors: alpha',1);
  // Premultiplied-alpha canvas rounding can shift RGB by several units at low alpha.
  brand.forEach((v,i)=>near(shadowChannels[i],v,'brand colors: shadow RGB',5));
}
export async function checkCascade(page) {
  near(parseFloat(await css(page.locator('#note'),'padding-left')),32,'cascade: scroll override');
  near(parseFloat(await css(page.locator('#note'),'padding-top')),24,'cascade: scroll rest');
  near(parseFloat(await css(page.locator('#visit-date'),'padding-left')),24,'cascade: shorthand override');
  near(parseFloat(await css(page.locator('#visit-date'),'padding-top')),16,'cascade: shorthand rest');
}
export async function checkReceipt(page) {
  await page.locator('[data-slot="13:00"]').click();
  assert.equal(await page.locator('[data-slot="13:00"]').getAttribute('aria-pressed'),'true','booking flow: selected state');
  assert.equal(await page.locator('[data-slot="09:00"]').getAttribute('aria-pressed'),'false','booking flow: previous state');
  assert(await page.locator('[data-slot="17:00"]').isDisabled(),'booking flow: unavailable');
  await page.locator('#confirm').click();
  assert(await page.locator('#receipt').isVisible(),'booking flow: receipt');
  assert.match(await page.locator('#receipt-text').textContent(),/Arrival 13:00.*£24\.00/,'booking flow: receipt values');
}
export async function checkPage(page,url,variant,theme,width) {
  await page.setViewportSize({width,height:1000});
  await page.goto(url);
  if((await page.locator('html').getAttribute('data-theme'))!==theme)await page.locator('#theme').click();
  await page.mouse.move(0,0);
  await page.waitForFunction(()=>document.getAnimations().every(a=>a.playState!=='running'));
  assert.equal(await page.locator('#theme').getAttribute('aria-pressed'),String(theme==='dark'));
  const box=await page.evaluate(()=>({w:innerWidth,s:document.documentElement.scrollWidth, bad:[...document.querySelectorAll('button,h1,h2,p,section,aside')].filter(e=>{const r=e.getBoundingClientRect();return r.width&&(r.left< -1||r.right>innerWidth+1)}).map(e=>e.id||e.tagName)}));
  assert(box.s<=box.w+1 && !box.bad.length,`page: overflow ${JSON.stringify(box)}`);
  assert.equal((await css(page.locator('#layout'),'grid-template-columns')).split(' ').length,width>=900?2:1,'cascade: responsive');
  await checkColors(page,variant,theme);await checkCascade(page);
}
export async function checkInteraction(page,url,variant) {
  await checkPage(page,url,variant,'light',1280);
  assert.equal(await css(page.locator('#confirm'),'transition-duration'),'0.16s','page: normal transition');
  await page.locator('#confirm').hover();await page.waitForTimeout(180);
  colorNear(await color(page.locator('#confirm'),'background-color'),hslChange(brands[variant],0,-.08),'brand colors: hover');
  await page.mouse.move(0,0);
  await page.locator('#theme').focus();await page.keyboard.press('Tab');
  assert.equal(await page.locator('[data-slot="09:00"]').evaluate(e=>e===document.activeElement),true,'cascade: keyboard navigation');
  assert.equal(await css(page.locator('[data-slot="09:00"]'),'outline-style'),'solid');
  assert.notEqual(await css(page.locator('[data-slot="09:00"]'),'outline-color'),'rgba(0, 0, 0, 0)');
  await checkReceipt(page);
  await page.locator('#theme').click();await page.reload();
  assert.equal(await page.locator('html').getAttribute('data-theme'),'dark','booking flow: persisted theme');
  await page.emulateMedia({reducedMotion:'reduce'});
  assert.equal(await css(page.locator('#confirm'),'transition-property'),'none','page: reduced motion');
  await page.locator('#confirm').hover();
  assert.equal(await page.locator('#confirm').evaluate(e=>e.getAnimations().filter(a=>a.playState==='running').length),0,'page: no running transition');
}
