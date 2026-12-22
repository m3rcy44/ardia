use ardia_state::WindowId;
use ardia_ui::Confirmation;
use futures::channel::oneshot;
use futures::future::{Either, select};

use crate::coordinator::AppCoordinator;
use crate::path_picker::{PathRequest, Picked};

impl AppCoordinator {
    pub(crate) fn choose_path(&self, request: PathRequest) -> oneshot::Receiver<Picked> {
        use ardia_engine::macos::dialogs::FilePanel;
        let panel = match &request {
            PathRequest::OpenFile { extensions } => FilePanel {
                extensions: extensions.clone(),
                ..FilePanel::default()
            },
            PathRequest::OpenFolder => FilePanel::open_folder(None, None),
            PathRequest::Save { name } => {
                let extension = std::path::Path::new(name)
                    .extension()
                    .map(|ext| ext.to_string_lossy().into_owned());
                let extensions: Vec<&str> = extension.iter().map(String::as_str).collect();
                FilePanel::save(name, &extensions)
            }
        };
        let shown = panel.show(None);
        let (answer, reply) = oneshot::channel();
        self.spawn(async move {
            let picked = shown
                .await
                .map(|paths| paths.into_iter().next())
                .map_err(|error| match error {
                    ardia_engine::EngineError::Service { message, .. } => message,
                    other => other.to_string(),
                });
            let _ = answer.send(picked);
        });
        reply
    }

    pub(crate) fn ask_for_files_to_open(
        &self,
        window: Option<WindowId>,
        private: bool,
    ) -> Result<(), String> {
        let engine = self.engine().ok_or("there's no engine")?;
        let parent = window
            .as_ref()
            .filter(|_| self.config.hosts_native_windows)
            .and_then(|id| self.engine_window(id));
        let reply = engine.choose_files_to_open(parent);
        let me = self.weak();
        self.spawn(async move {
            let answer = reply.await;
            let Some(me) = me.upgrade() else {
                return;
            };
            match answer {
                Ok(paths) => me.open_chosen_files(window.as_ref(), private, paths),
                Err(problem) => {
                    me.say_the_file_picker_failed(window.as_ref(), &problem.to_string());
                }
            }
        });
        Ok(())
    }

    pub(crate) fn show_text_prompt(
        &self,
        window: &WindowId,
        prompt: ardia_ui::TextPrompt,
        _: &mut gpui::Window,
        _: &mut gpui::App,
    ) -> oneshot::Receiver<Option<String>> {
        let (answer, reply) = oneshot::channel();
        use ardia_engine::macos::dialogs::Alert;
        let alert = Alert::prompt(
            &prompt.title,
            &prompt.message,
            &prompt.value,
            &prompt.placeholder,
            &prompt.confirm,
        );
        let parent = self
            .config
            .hosts_native_windows
            .then(|| self.engine_window(window))
            .flatten()
            .and_then(|engine_window| {
                self.engine()
                    .and_then(|engine| engine.native_window_handle(engine_window).ok())
            });
        let shown = alert.show(parent.as_ref());
        self.spawn_under(crate::counted::token(), async move {
            let typed = shown
                .await
                .ok()
                .filter(|response| response.chose(0))
                .and_then(|response| response.entered_text().map(str::to_owned));
            let _ = answer.send(typed);
        });
        reply
    }

    pub(crate) fn prompt_attached(
        &self,
        window: &mut gpui::Window,
        _: &mut gpui::App,
        question: Confirmation,
    ) -> oneshot::Receiver<bool> {
        self.ask_with_parent(crate::host_window::backend::sheet_parent(window), question)
    }

    pub(crate) fn prompt_in_window(
        &self,
        window: &WindowId,
        question: Confirmation,
        cancel: &str,
        unshown: bool,
        answer: oneshot::Sender<bool>,
    ) {
        let shown = self.confirm_alert(window, &question, cancel, None);
        self.spawn_under(crate::counted::token(), async move {
            let _ = answer.send(shown.await.map_or(unshown, |choice| choice.chose(0)));
        });
    }

    pub(crate) fn prompt_in_window_seen(
        &self,
        window: &WindowId,
        question: Confirmation,
        mut answer: oneshot::Sender<Option<bool>>,
    ) {
        use ardia_engine::macos::dialogs::Alert;
        let tag = {
            let mut bridge = self.bridge.lock();
            bridge.webkit.next_confirm += 1;
            format!("withdrawable-question-{}", bridge.webkit.next_confirm)
        };
        let shown = self.confirm_alert(window, &question, "Cancel", Some(&tag));
        let request = shown.request();
        self.spawn_under(crate::counted::token(), async move {
            let given = match select(shown, answer.cancellation()).await {
                Either::Left((given, _)) => given,
                Either::Right(((), shown)) => {
                    if let Some(request) = request
                        && let Err(problem) = Alert::take_away(request)
                    {
                        log::debug!("the question had closed by itself: {problem}");
                    }
                    drop(shown.await);
                    return;
                }
            };
            let _ = answer.send(
                given
                    .ok()
                    .filter(|choice| choice.shown)
                    .map(|choice| choice.chose(0)),
            );
        });
    }

    fn ask_with_parent(
        &self,
        parent: Option<ardia_engine::NativeWindow>,
        question: Confirmation,
    ) -> oneshot::Receiver<bool> {
        use ardia_engine::macos::dialogs::Alert;
        let (answer, reply) = oneshot::channel();
        let mut alert = Alert::confirm(
            &question.title,
            &question.message,
            &question.confirm,
            "Cancel",
        );
        if question.destructive {
            alert = alert.destructive();
        }
        let shown = alert.show(parent.as_ref());
        self.spawn_under(crate::counted::token(), async move {
            let _ = answer.send(shown.await.is_ok_and(|choice| choice.chose(0)));
        });
        reply
    }

    fn confirm_alert(
        &self,
        window: &WindowId,
        question: &Confirmation,
        cancel: &str,
        withdrawable_as: Option<&str>,
    ) -> ardia_engine::Reply<ardia_engine::macos::dialogs::AlertResponse> {
        use ardia_engine::macos::dialogs::Alert;
        let mut alert = Alert::confirm(
            &question.title,
            &question.message,
            &question.confirm,
            cancel,
        );
        if question.destructive {
            alert = alert.destructive();
        }
        if let Some(tag) = withdrawable_as {
            alert = alert.dismissable_as(tag);
        }
        let parent = self
            .config
            .hosts_native_windows
            .then(|| self.engine_window(window))
            .flatten()
            .and_then(|engine_window| {
                self.engine()
                    .and_then(|engine| engine.native_window_handle(engine_window).ok())
            });
        alert.show(parent.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use ardia_engine::mock::MockCall;
    use ardia_engine::{BrowserEngine, MockBrowserEngine};
    use ardia_state::ids::IdGen;

    use crate::coordinator::{AppCoordinator, CoordinatorConfig};

    #[test]
    fn open_file_asks_the_engine_and_opens_what_was_chosen() {
        let store = Arc::new(crate::test_fixtures::fresh_store(IdGen::with_launch(
            "open-file",
        )));
        let engine = Arc::new(MockBrowserEngine::started());
        let shared: Arc<dyn BrowserEngine> = engine.clone();
        let app = AppCoordinator::new(store, shared, CoordinatorConfig::default());
        app.start();
        app.poll_parked();
        engine.set_chosen_files([
            PathBuf::from("/tmp/ardia notes.html"),
            PathBuf::from("relative.txt"),
        ]);
        app.run_command("openFile", None).unwrap();
        app.poll_parked();
        assert!(engine.calls().contains(&MockCall::ChooseFilesToOpen(None)));
        let state = app.store().snapshot();
        let opened: Vec<&str> = state.tabs.values().map(|tab| tab.url.as_str()).collect();
        assert!(opened.contains(&"file:///tmp/ardia%20notes.html"));
        assert!(opened.iter().all(|url| !url.contains("relative")));
    }
}
