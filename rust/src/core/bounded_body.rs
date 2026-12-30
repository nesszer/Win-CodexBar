//! Reads a response body up to a byte limit. The limit counts decoded bytes, so
//! a small compressed reply cannot grow past it.

use futures::{Stream, StreamExt};

#[derive(Debug, PartialEq)]
pub enum BoundedBodyError<E> {
    TooLarge,
    Read(E),
}

/// `max_bytes` applies to the body after decompression.
pub async fn read_bounded_response(
    response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedBodyError<reqwest::Error>> {
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err(BoundedBodyError::TooLarge);
    }
    read_bounded_stream(response.bytes_stream(), max_bytes).await
}

async fn read_bounded_stream<S, B, E>(
    stream: S,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedBodyError<E>>
where
    S: Stream<Item = Result<B, E>>,
    B: AsRef<[u8]>,
{
    let mut stream = Box::pin(stream);
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(BoundedBodyError::Read)?;
        let chunk = chunk.as_ref();
        if chunk.len() > max_bytes.saturating_sub(body.len()) {
            return Err(BoundedBodyError::TooLarge);
        }
        body.extend_from_slice(chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::stream;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// 4,096 `0` characters, compressed with gzip.
    const ZIPPED: &str =
        "1f8b08000000000002ffedc1010d000000c2a04aef9fce1e0e28000000e0dd001b9f847900100000";

    async fn read_zipped(max_bytes: usize) -> Result<Vec<u8>, BoundedBodyError<reqwest::Error>> {
        let body: Vec<u8> = (0..ZIPPED.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&ZIPPED[at..at + 2], 16).unwrap())
            .collect();
        assert!(body.len() < 64);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(sock.read_u8().await.unwrap());
            }
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            sock.write_all(&[head.into_bytes(), body].concat())
                .await
                .ok();
            sock.shutdown().await.ok();
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        read_bounded_response(client.get(url).send().await.unwrap(), max_bytes).await
    }

    #[tokio::test]
    async fn the_limit_counts_decompressed_bytes() {
        assert!(matches!(
            read_zipped(4095).await,
            Err(BoundedBodyError::TooLarge)
        ));
        assert_eq!(read_zipped(4096).await.unwrap(), vec![b'0'; 4096]);
    }

    #[tokio::test]
    async fn bounded_stream_rejects_oversized_body_without_content_length() {
        const MAX_BYTES: usize = 8;
        let body = stream::iter([Ok::<_, ()>(vec![0_u8; MAX_BYTES - 1]), Ok(vec![1_u8; 2])]);

        assert_eq!(
            read_bounded_stream(body, MAX_BYTES).await,
            Err(BoundedBodyError::TooLarge)
        );
    }

    #[tokio::test]
    async fn bounded_stream_accepts_body_at_limit() {
        let body = stream::iter([Ok::<_, ()>(vec![1_u8; 4]), Ok(vec![2_u8; 4])]);

        assert_eq!(
            read_bounded_stream(body, 8).await,
            Ok(vec![1, 1, 1, 1, 2, 2, 2, 2])
        );
    }

    #[tokio::test]
    async fn bounded_stream_reports_read_failure() {
        let body = stream::iter([
            Ok::<_, &'static str>(vec![1_u8]),
            Err("network read failed"),
        ]);

        assert_eq!(
            read_bounded_stream(body, 8).await,
            Err(BoundedBodyError::Read("network read failed"))
        );
    }
}
