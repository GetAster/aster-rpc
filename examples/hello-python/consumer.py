import asyncio
from aster import AsterClient


async def main():
    async with AsterClient() as c:
        # The dynamic proxy builds XLANG requests from the published contract --
        # methods are discovered from the producer's published contract.
        hello = await c.proxy("HelloService")
        resp = await hello.say_hello({"name": "World"})
        print(resp["message"])  # Hello, World!


asyncio.run(main())
