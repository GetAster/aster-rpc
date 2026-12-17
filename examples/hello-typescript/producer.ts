import { AsterServer } from '@aster-rpc/aster';
import { HelloService } from './service.js';

const server = new AsterServer({
  services: [new HelloService()], // No enrollment configured: an open server.
});
await server.start();
console.log("Producer ready at:", server.address);
// Keep this standalone Node process alive while native work is pending.
const keepAlive = setInterval(() => {}, 60_000);
try {
  await server.serve();
} finally {
  clearInterval(keepAlive);
  await server.close();
}
