import { AsterClientWrapper } from '@aster-rpc/aster';
import { HelloService, HelloRequest } from './service.js';
import { SERVICES, WIRE_TYPES, BUILD_ALL_TYPES } from './aster-rpc.generated.js';

const client = new AsterClientWrapper({
  address: process.env.ASTER_ENDPOINT_ADDR!,
  generated: { SERVICES, WIRE_TYPES, buildAllTypes: BUILD_ALL_TYPES },
});
try {
  await client.connect();

  const hello = await client.client(HelloService);
  const resp = await hello.sayHello(new HelloRequest({ name: "World" }));
  console.log(resp.message); // Hello, World!
} finally {
  await client.close();
}
