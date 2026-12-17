use aster::rpc::{AsterClient, AsterServer};
use fory_derive::ForyStruct;

#[derive(ForyStruct, aster::AsterType, Debug, Default, Clone)]
#[aster(wire = "hello/Request")]
struct Request {
    name: String,
}

#[derive(ForyStruct, aster::AsterType, Debug, Default, Clone)]
#[aster(wire = "hello/Response")]
struct Response {
    message: String,
}

#[aster::service(name = "Echo", version = 1)]
trait Echo {
    async fn hello(&self, request: Request) -> aster::Result<Response>;
}

struct EchoImpl;

#[aster::rpc::async_trait]
impl Echo for EchoImpl {
    async fn hello(&self, request: Request) -> aster::Result<Response> {
        Ok(Response { message: format!("Hello, {}!", request.name) })
    }
}

#[tokio::main]
async fn main() -> aster::Result<()> {
    let server = AsterServer::builder()
        .service(EchoServer::new(EchoImpl))
        .start()
        .await?;
    let client = AsterClient::builder()
        .address(server.address()?)
        .connect()
        .await?;

    let echo = EchoClient::new(&client);
    let response = echo.hello(Request { name: "Rust".into() }).await?;
    println!("{}", response.message);

    client.close().await;
    server.shutdown().await;
    Ok(())
}
