'use strict'
const { setImmediate: yieldTurn } = require('node:timers/promises')
const { resource, fail, SOURCE_BYTES, CAPTURE_BYTES } = require('./validation.cjs')
const SLICE_UNITS = 65536
const BATCH_UNITS = 1024 * 1024

// Owns only references to the already snapshotted immutable source strings.
// A resumable cursor keeps exact quotas before any native input materialization.
class SourceByteCounter {
  constructor(input) {
    this.sources = input.kind === 'init' ? input.sources : [{ text: input.text }]
    this.index = 0
    this.offset = 0
    this.sourceBytes = 0
    this.total = 0
  }
  advance() {
    let units = 0
    while (this.index < this.sources.length) {
      const text = this.sources[this.index].text
      let end = Math.min(text.length, this.offset + SLICE_UNITS)
      if (end < text.length) {
        const last = text.charCodeAt(end - 1)
        if (last >= 0xd800 && last <= 0xdbff) end++ // Retain a potential pair; reject malformed chunks below.
      }
      const chunk = text.slice(this.offset, end)
      if (!chunk.isWellFormed()) fail('text', 'Expected a well-formed string')
      this.sourceBytes += Buffer.byteLength(chunk, 'utf8')
      units += end - this.offset
      this.offset = end
      if (this.sourceBytes > SOURCE_BYTES) resource('source bytes', SOURCE_BYTES)
      if (end === text.length) {
        this.total += this.sourceBytes
        if (this.total > CAPTURE_BYTES) resource('capture bytes', CAPTURE_BYTES)
        this.index++
        this.offset = 0
        this.sourceBytes = 0
      }
      if (units >= BATCH_UNITS && this.index < this.sources.length) return false
    }
    return true
  }
}
async function check(input, checkpoint) {
  const counter = new SourceByteCounter(input)
  while (true) {
    checkpoint()
    if (counter.advance()) return
    await yieldTurn()
  }
}
module.exports = { SourceByteCounter, check, SLICE_UNITS, BATCH_UNITS }
