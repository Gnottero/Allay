//! Commands that talk to the running service.

use crate::Failure;
use crate::control::{Client, Reply, Request};

pub async fn status() -> Result<(), Failure> {
    let mut client = Client::require().await?;
    let Reply::Status(status) = client.ask(&Request::Status).await? else {
        return Err("unexpected reply from the service".into());
    };
    println!("Receiving into {} on port {}", status.dir, status.port);
    match status.visible {
        Some(seconds) => println!(
            "Visible to unpaired devices for {} more minutes",
            seconds.div_ceil(60)
        ),
        None => println!("Only paired devices may send"),
    }
    for (id, what) in status.waiting {
        println!("\n{id}: {what}\n  allay accept {id}, or allay reject {id}");
    }
    Ok(())
}

pub async fn answer(id: u32, accept: bool) -> Result<(), Failure> {
    let mut client = Client::require().await?;
    client.ask(&Request::Answer { id, accept }).await?;
    println!("{}", if accept { "Accepted" } else { "Rejected" });
    Ok(())
}

pub async fn visible(on: bool) -> Result<(), Failure> {
    let mut client = Client::require().await?;
    client.ask(&Request::Visible { on }).await?;
    if on {
        println!("Visible to unpaired devices for 10 minutes; you will be asked about each");
    } else {
        println!("Only paired devices may send");
    }
    Ok(())
}
