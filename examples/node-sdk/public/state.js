/** @typedef {{id:string,epoch:number,revision:number}} Revision */
/** @param {Revision} incoming @param {Revision|null} current @param {string} selected */
export function acceptsSnapshot(incoming, current, selected) {
  return incoming.id === selected && (!current || incoming.epoch > current.epoch ||
    (incoming.epoch === current.epoch && incoming.revision >= current.revision));
}
