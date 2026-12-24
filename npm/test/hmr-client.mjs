// A minimal WebSocket client for the Vite HMR channel. Node 20 has no WebSocket, and the
// test needs only the text messages that the server sends.
import { randomBytes } from 'node:crypto';
import http from 'node:http';

export function connectHmr(server) {
  const { address, port } = server.httpServer.address();
  const request = http.request({
    host: address,
    port,
    path: `/?token=${server.config.webSocketToken}`,
    headers: {
      Host: `localhost:${port}`,
      Connection: 'Upgrade',
      Upgrade: 'websocket',
      'Sec-WebSocket-Key': randomBytes(16).toString('base64'),
      'Sec-WebSocket-Version': '13',
      'Sec-WebSocket-Protocol': 'vite-hmr',
    },
  });
  return new Promise((resolve, reject) => {
    request.on('response', (response) => reject(new Error(`No WebSocket upgrade: ${response.statusCode}`)));
    request.on('error', reject);
    request.on('upgrade', (_response, socket, head) => {
      const messages = [];
      let buffer = head;
      const read = () => {
        // Server frames are not masked: FIN+opcode, length, payload.
        while (buffer.length >= 2) {
          let length = buffer[1] & 0x7f;
          let offset = 2;
          if (length === 126) {
            if (buffer.length < 4) return;
            length = buffer.readUInt16BE(2);
            offset = 4;
          } else if (length === 127) {
            if (buffer.length < 10) return;
            length = Number(buffer.readBigUInt64BE(2));
            offset = 10;
          }
          if (buffer.length < offset + length) return;
          const opcode = buffer[0] & 0x0f;
          const payload = buffer.subarray(offset, offset + length);
          buffer = buffer.subarray(offset + length);
          if (opcode === 1) messages.push(JSON.parse(payload.toString('utf8')));
        }
      };
      socket.on('data', (chunk) => {
        buffer = Buffer.concat([buffer, chunk]);
        read();
      });
      socket.on('error', () => {});
      read();
      resolve({
        messages,
        of: (type) => messages.filter((message) => message.type === type),
        close: () => socket.destroy(),
      });
    });
    request.end();
  });
}
