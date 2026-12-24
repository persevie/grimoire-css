// Browser checks for both booking implementations, including a brand change.
// Usage: BENCH_DEPS=/path/to/deps node check.mjs /path/to/grimoire_css /new/output/dir
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {cpSync, mkdirSync, readFileSync, writeFileSync, readdirSync, symlinkSync, existsSync} from 'node:fs';
import {resolve,join} from 'node:path';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {serve} from '../forma/contract.mjs';
import {checkPage,checkInteraction,checkColors,checkCascade,checkReceipt} from './contract.mjs';
const here=import.meta.dirname;
const [binaryArg,outputArg]=process.argv.slice(2);
if(!binaryArg||!outputArg||!process.env.BENCH_DEPS) throw new Error('Usage: BENCH_DEPS=/path/to/deps node check.mjs BINARY NEW_OUTPUT_DIRECTORY');
const out=resolve(outputArg);
assert(!existsSync(out),'Use a new output directory');mkdirSync(out,{recursive:true});
const req=createRequire(resolve(process.env.BENCH_DEPS,'package.json'));
const {chromium}=req('playwright-core');
const binary=resolve(binaryArg);
const deps=resolve(process.env.TAILWIND_DEPS||join(here,'tailwind'));
const sha=p=>createHash('sha256').update(readFileSync(p)).digest('hex');
const receipts=[];let serial=0;
function build(root,stack,opt=true){
 const cwd=join(root,stack),cmd=stack==='grimoire'?[binary,'build',...(opt?['--optimize']:[])]:[process.execPath,join(deps,'node_modules/@tailwindcss/cli/dist/index.mjs'),'-i','styles.css','-o','dist/site.css',...(opt?['--minify']:[])];
 const r=spawnSync(cmd[0],cmd.slice(1),{cwd,encoding:'utf8',timeout:30000});
 writeFileSync(join(out,`build-${++serial}.json`),JSON.stringify({cwd,cmd,exit:r.status,stdout:r.stdout,stderr:r.stderr},null,2));
 assert.equal(r.status,0,r.stderr);return Object.fromEntries(readdirSync(join(cwd,'dist')).sort().map(f=>[f,sha(join(cwd,'dist',f))]));
}
function copy(name){
 const root=join(out,name);cpSync(here,root,{recursive:true,filter:p=>!['node_modules','dist'].includes(p.split('/').at(-1))});
 symlinkSync(join(deps,'node_modules'),join(root,'tailwind/node_modules'));return root;
}
const sources={};for(const stack of ['grimoire','tailwind'])for(const f of ['index.html',stack==='grimoire'?'grimoire/config/grimoire.config.json':'styles.css'])sources[`${stack}/${f}`]=sha(join(here,stack,f));
writeFileSync(join(out,'environment.json'),JSON.stringify({binary:sha(binary),node:process.version,tailwind:'4.3.3',sources},null,2));
const roots={};
for(const variant of ['base','changed']){
 const root=roots[variant]=copy(variant);
 if(variant==='changed')for(const f of ['grimoire/grimoire/config/grimoire.config.json','tailwind/styles.css']){
  const p=join(root,f),s=readFileSync(p,'utf8');assert.equal(s.split('#245c46').length,2);writeFileSync(p,s.replace('#245c46','#713f64'));
 }
 for(const stack of ['grimoire','tailwind'])build(root,stack);
}
const browser=await chromium.launch({executablePath:process.env.CHROME||'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',headless:true});
try {
 for(const variant of ['base','changed']){
  const server=await serve(roots[variant]);
  try{for(const stack of ['grimoire','tailwind']){
   const context=await browser.newContext(),page=await context.newPage(),errors=[];page.on('pageerror',e=>errors.push(String(e)));page.on('request',r=>assert(new URL(r.url()).hostname==='127.0.0.1','external request'));
   const url=`${server.url}/${stack}/index.html`;
   for(const width of [320,360,768,1280])for(const theme of ['light','dark']){
    await checkPage(page,url,variant,theme,width);await page.screenshot({path:join(out,`${variant}-${stack}-${width}-${theme}.png`),fullPage:true});
    receipts.push({variant,stack,width,theme,status:'Pass'});
   }
   await checkInteraction(page,url,variant);assert.deepEqual(errors,[]);receipts.push({variant,stack,interaction:'Pass'});await context.close();
  }}finally{await server.close()}
 }
 // Reversing class and source order must not change the generated CSS.
 const permutation=copy('permuted');
 for(const stack of ['grimoire','tailwind']){
  const p=join(permutation,stack,'index.html');let html=readFileSync(p,'utf8');
  const values=[...html.matchAll(/class="([^"]*)"/g)].map(m=>m[1]);
  writeFileSync(p,html.replace(/class="([^"]*)"/g,(_,v)=>`class="${v.split(/\s+/).reverse().join(' ')}"`));
  writeFileSync(join(permutation,stack,'fragments.txt'),values.reverse().map(v=>`<div class="${v}"></div>`).join('\n'));
  if(stack==='grimoire') {const c=join(permutation,stack,'grimoire/config/grimoire.config.json'),j=JSON.parse(readFileSync(c));j.projects[0].inputPaths.reverse();writeFileSync(c,JSON.stringify(j,null,2));}
  else {const c=join(permutation,stack,'styles.css');writeFileSync(c,readFileSync(c,'utf8').replace('@source "./index.html";\n@source "./fragments.txt";','@source "./fragments.txt";\n@source "./index.html";'));}
  for(const optimized of [false,true]){
   const before=build(roots.base,stack,optimized),after=build(permutation,stack,optimized);assert.deepEqual(after,before,'output invariance');receipts.push({stack,optimized,cascadeIdentity:'Pass',hashes:after});
  }
 }
 const server=await serve(permutation);
 try {for(const stack of ['grimoire','tailwind']){const page=await browser.newPage();await checkPage(page,`${server.url}/${stack}/index.html`,'base','light',1280);await page.close();}}finally{await server.close();}
 // Negative controls manipulate copied DOM only; expected values stay fixed.
 const controlsServer=await serve(roots.base);
 try {for(const stack of ['grimoire','tailwind'])for(const control of ['selected','padding','receipt']){
  const page=await browser.newPage();await checkPage(page,`${controlsServer.url}/${stack}/index.html`,'base','light',1280);
  if(control==='selected')await page.locator('[aria-pressed=true][data-slot]').evaluate(e=>e.style.backgroundColor='red');
  if(control==='padding')await page.locator('#note').evaluate(e=>{e.classList.remove('padding-left:32px');e.classList.remove('pl-8')});
  if(control==='receipt')await page.locator('#booking').evaluate(e=>e.addEventListener('submit',()=>{document.querySelector('#receipt-text').textContent='Wrong slot'}));
  await page.waitForFunction(()=>document.getAnimations().every(a=>a.playState!=='running'));
  await assert.rejects(()=>control==='selected'?checkColors(page,'base','light'):control==='padding'?checkCascade(page):checkReceipt(page));
  receipts.push({stack,negative:control,detected:true});await page.close();
 }}finally{await controlsServer.close();}
 writeFileSync(join(out,'result.json'),JSON.stringify({status:'Pass',browser:browser.version(),receipts},null,2)+'\n');
 console.log(`Pass: ${receipts.length} receipts; browser/cascade/negative controls`);
}catch(e){writeFileSync(join(out,'result.json'),JSON.stringify({status:'Fail',error:e.stack,receipts},null,2));throw e;}finally{await browser.close();}
