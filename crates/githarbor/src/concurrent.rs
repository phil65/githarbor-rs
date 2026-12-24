//! Many requests at once, but not too many.

use std::future::Future;

use tokio::task::JoinSet;

use crate::error::{Error, Result};

/// Requests at a time.
const CONCURRENCY: usize = 8;

/// Run `f` over `items` with bounded concurrency, keeping the order; the first error wins.
pub(crate) async fn map_concurrent<T, R, F, Fut>(items: Vec<T>, f: F) -> Result<Vec<R>>
where
    R: Send + 'static,
    F: Fn(T) -> Fut,
    Fut: Future<Output = Result<R>> + Send + 'static,
{
    let mut results: Vec<Option<R>> = std::iter::repeat_with(|| None).take(items.len()).collect();
    let mut pending = items.into_iter().enumerate();
    let mut running = JoinSet::new();
    loop {
        while running.len() < CONCURRENCY {
            let Some((index, item)) = pending.next() else {
                break;
            };
            let task = f(item);
            running.spawn(async move { (index, task.await) });
        }
        let Some(joined) = running.join_next().await else {
            break;
        };
        let (index, result) = joined.map_err(|e| Error::Io(std::io::Error::other(e)))?;
        results[index] = Some(result?);
    }
    Ok(results.into_iter().flatten().collect())
}
