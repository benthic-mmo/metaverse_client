use crate::error::SimTimeError;
use metaverse_messages::http::environment_data::DayCycle;
use reqwest::Client;

/// Retrieve environment time from the server's capability url
pub async fn fetch_environment_time(
    capability_url: &String,
    client: Client,
) -> Result<(), SimTimeError> {
    let response = client.get(capability_url).send().await?.bytes().await?;
    let _day_cycle = DayCycle::from_bytes(&response)?;
    Ok(())
}
