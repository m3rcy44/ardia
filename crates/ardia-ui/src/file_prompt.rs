use std::fmt::Display;
use std::future::Future;
use std::path::PathBuf;

pub async fn chosen_path<E: Display>(
    answer: impl Future<Output = Result<anyhow::Result<Option<Vec<PathBuf>>>, E>>,
    picker: &str,
) -> Option<PathBuf> {
    single_path(answer.await).unwrap_or_else(|problem| {
        log::error!("the {picker} picker failed: {problem}");
        None
    })
}

pub async fn picked_path<E: Display>(
    answer: impl Future<Output = Result<anyhow::Result<Option<Vec<PathBuf>>>, E>>,
) -> Result<Option<PathBuf>, String> {
    single_path(answer.await)
}

pub async fn picked_paths<E: Display>(
    answer: impl Future<Output = Result<anyhow::Result<Option<Vec<PathBuf>>>, E>>,
) -> Result<Vec<PathBuf>, String> {
    all_paths(answer.await)
}

pub async fn picked_new_path<E: Display>(
    answer: impl Future<Output = Result<anyhow::Result<Option<PathBuf>>, E>>,
) -> Result<Option<PathBuf>, String> {
    new_path(answer.await)
}

fn new_path<E: Display>(
    answer: Result<anyhow::Result<Option<PathBuf>>, E>,
) -> Result<Option<PathBuf>, String> {
    answered(answer)
}

fn answered<T, E: Display>(answer: Result<anyhow::Result<T>, E>) -> Result<T, String> {
    match answer {
        Ok(picked) => picked.map_err(|error| format!("{error:#}")),
        Err(error) => Err(format!("the picker closed without an answer: {error}")),
    }
}

fn single_path<E: Display>(
    answer: Result<anyhow::Result<Option<Vec<PathBuf>>>, E>,
) -> Result<Option<PathBuf>, String> {
    match <[PathBuf; 1]>::try_from(all_paths(answer)?) {
        Ok([path]) => Ok(Some(path)),
        Err(paths) if paths.is_empty() => Ok(None),
        Err(paths) => Err(format!(
            "the picker returned {} paths instead of one",
            paths.len()
        )),
    }
}

fn all_paths<E: Display>(
    answer: Result<anyhow::Result<Option<Vec<PathBuf>>>, E>,
) -> Result<Vec<PathBuf>, String> {
    Ok(answered(answer)?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::{all_paths, chosen_path, new_path, picked_new_path, single_path};
    use futures::executor::block_on;
    use std::path::PathBuf;

    type Answer = Result<anyhow::Result<Option<Vec<PathBuf>>>, &'static str>;

    fn chosen(answer: Answer) -> Option<PathBuf> {
        block_on(chosen_path(async { answer }, "test"))
    }

    #[test]
    fn picks_the_one_chosen_path() {
        let answer: Answer = Ok(Ok(Some(vec![PathBuf::from("bookmarks.html")])));
        assert_eq!(chosen(answer), Some(PathBuf::from("bookmarks.html")));
    }

    #[test]
    fn cancelling_or_choosing_nothing_is_not_a_problem() {
        assert_eq!(single_path::<&str>(Ok(Ok(None))), Ok(None));
        assert_eq!(single_path::<&str>(Ok(Ok(Some(Vec::new())))), Ok(None));
    }

    #[test]
    fn more_than_one_path_chooses_nothing_and_is_logged() {
        let answer: Answer = Ok(Ok(Some(vec![
            PathBuf::from("bookmarks.html"),
            PathBuf::from("other.html"),
        ])));
        assert_eq!(
            single_path(answer),
            Err("the picker returned 2 paths instead of one".to_owned())
        );
        let answer: Answer = Ok(Ok(Some(vec![
            PathBuf::from("bookmarks.html"),
            PathBuf::from("other.html"),
        ])));
        assert_eq!(chosen(answer), None);
    }

    #[test]
    fn picking_several_files_keeps_them_all_in_order() {
        let paths = vec![PathBuf::from("b.html"), PathBuf::from("a.html")];
        assert_eq!(all_paths::<&str>(Ok(Ok(Some(paths.clone())))), Ok(paths));
        assert_eq!(all_paths::<&str>(Ok(Ok(None))), Ok(Vec::new()));
        assert_eq!(
            all_paths::<&str>(Err("canceled")),
            Err("the picker closed without an answer: canceled".to_owned())
        );
    }

    #[test]
    fn a_save_picker_answers_its_path_cancel_or_problem() {
        let saved: Result<anyhow::Result<Option<PathBuf>>, &str> =
            Ok(Ok(Some(PathBuf::from("Ardia Bookmarks.html"))));
        assert_eq!(
            block_on(picked_new_path(async { saved })),
            Ok(Some(PathBuf::from("Ardia Bookmarks.html")))
        );
        assert_eq!(new_path::<&str>(Ok(Ok(None))), Ok(None));
        assert_eq!(
            new_path::<&str>(Ok(Err(anyhow::anyhow!("Show failed")))),
            Err("Show failed".to_owned())
        );
        assert_eq!(
            new_path::<&str>(Err("canceled")),
            Err("the picker closed without an answer: canceled".to_owned())
        );
    }

    #[test]
    fn failed_and_dropped_pickers_choose_nothing_and_are_logged() {
        assert_eq!(
            single_path::<&str>(Ok(Err(anyhow::anyhow!("Show failed")))),
            Err("Show failed".to_owned())
        );
        assert_eq!(
            single_path(Err("canceled")),
            Err("the picker closed without an answer: canceled".to_owned())
        );
        assert_eq!(chosen(Err("canceled")), None);
    }
}
