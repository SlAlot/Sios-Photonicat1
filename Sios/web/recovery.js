// A write may drop the connection. Read back the result before deciding what happened.
export async function reconnect(read, {accept = ()=>true, waiting = ()=>{}, timeout = 45000,
  interval = 1500, now = Date.now, pause = ms=>new Promise(resolve=>setTimeout(resolve,ms))} = {}) {
  const deadline = now()+timeout;
  while (true) {
    try {
      const value = await read();
      if (accept(value)) return value;
    } catch (error) {
      if (!['offline','rpc','unavailable'].includes(error.code)) throw error;
    }
    if (now() >= deadline) return null;
    waiting();
    await pause(Math.min(interval,deadline-now()));
  }
}
