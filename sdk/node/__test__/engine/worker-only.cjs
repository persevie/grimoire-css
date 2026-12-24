// Run in a separate process whose main thread never imports the native image.
'use strict'
const { Worker } = require('node:worker_threads')
const assert = require('node:assert/strict')
const modulePath = require.resolve('@persevie/grimoire-css-sdk/engine')
const source = `const {parentPort,workerData}=require('node:worker_threads');const sdk=require(workerData.modulePath);(async()=>{const s=await sdk.createSession({name:'p',sources:[{id:'a',text:'"width:2px"'+' '.repeat(16*1024*1024-11)}]});if(workerData.mode==='close'){await s.close();parentPort.postMessage('done');parentPort.close();}else if(workerData.mode==='idle'){parentPort.postMessage('ready');setInterval(()=>{},1000);}else{if(workerData.mode==='busy'){const native=require(require('node:path').join(require('node:path').dirname(workerData.modulePath),'../index.js'));const original=native.NativeTicket.prototype.execute;native.NativeTicket.prototype.execute=function(input){const promise=Reflect.apply(original,this,[input]);if(input.kind==='update')parentPort.postMessage('ready');return promise;};}const p=s.updateSource({id:'a',version:1,text:'"width:3px"'+' '.repeat(64*1024*1024-11)});p.catch(()=>{});if(workerData.mode==='preparing')parentPort.postMessage('ready');setInterval(()=>{},1000);}})().catch(e=>{throw e});`
;(async () => {
  for (let i = 0; i < 32; i++) {
    const mode = ['close', 'idle', 'busy', 'preparing'][i % 4]
    const w = new Worker(source, { eval: true, workerData: { modulePath, mode } })
    await new Promise((res, rej) => {
      w.once('error', rej)
      w.once('message', res)
    })
    if (mode === 'close')
      await new Promise((res, rej) => {
        w.once('error', rej)
        w.once('exit', (code) => {
          assert.equal(code, 0)
          res()
        })
      })
    else await w.terminate()
  }
  console.log(
    JSON.stringify({
      outcome: 'Pass',
      worker_only_unload_reload: 32,
      modes: ['close', 'idle', 'busy-after-native-dispatch', 'preparing-before-native-dispatch'],
    }),
  )
})().catch((e) => {
  console.error(e)
  process.exitCode = 1
})
