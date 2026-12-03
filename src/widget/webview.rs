use crate::core::layout;
use crate::core::mouse;
use crate::core::renderer;
use crate::core::widget;
use crate::core::window;
use crate::core::{Element, Event, Layout, Length, Rectangle, Shell, Size, Widget};

use iced_runtime::Task;
use iced_runtime::futures::futures::channel::oneshot;
use iced_runtime::task;

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

#[cfg(target_os = "macos")]
use std::cell::Cell;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

pub use cookie::Cookie;
pub use url::Url;

pub type Error = Arc<wry::Error>;

pub struct Webview<'a, Message> {
    source: Source<'a>,
    width: Length,
    height: Length,
    headers: Cow<'a, header::Map>,
    cookies: Cow<'a, [Cookie]>,
    on_navigate: fn(Url) -> bool,
    on_load: Option<Box<dyn Fn(Load) -> Message + 'a>>,
    on_error: Option<Box<dyn Fn(Error) -> Message + 'a>>,
    on_new_window: Option<Box<dyn Fn(Url) -> Message + 'a>>,
    id: Option<widget::Id>,
    data_directory: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source<'a> {
    Url(Cow<'a, str>),
    Html(Cow<'a, str>),
}

impl Source<'_> {
    fn to_static(&self) -> Source<'static> {
        match self {
            Source::Url(url) => Source::Url(Cow::Owned(url.clone().into_owned())),
            Source::Html(html) => Source::Html(Cow::Owned(html.clone().into_owned())),
        }
    }
}

impl From<String> for Source<'_> {
    fn from(url: String) -> Self {
        Source::Url(url.into())
    }
}

impl<'a> From<&'a str> for Source<'a> {
    fn from(url: &'a str) -> Self {
        Source::Url(Cow::Borrowed(url))
    }
}

pub mod header {
    pub use wry::http::HeaderMap as Map;
    pub use wry::http::HeaderName as Name;
    pub use wry::http::HeaderValue as Value;

    pub use wry::http::header::COOKIE;
    pub use wry::http::header::ORIGIN;
    pub use wry::http::header::REFERER;
    pub use wry::http::header::REFERRER_POLICY;
    pub use wry::http::header::USER_AGENT;

    use std::borrow::Cow;

    pub trait IntoMap<'a> {
        fn into(self) -> Cow<'a, Map>;
    }

    impl<'a> IntoMap<'a> for Map {
        fn into(self) -> Cow<'a, Map> {
            Cow::Owned(self)
        }
    }

    impl<'a> IntoMap<'a> for &'a Map {
        fn into(self) -> Cow<'a, Map> {
            Cow::Borrowed(self)
        }
    }
}

pub mod cookie {
    pub use wry::cookie::CookieBuilder as Builder;
    pub use wry::cookie::SameSite;

    pub type Cookie = wry::cookie::Cookie<'static>;
    pub type Jar = Vec<Cookie>;

    use std::borrow::Cow;

    pub trait IntoJar<'a> {
        fn into(self) -> Cow<'a, [Cookie]>;
    }

    impl<'a> IntoJar<'a> for Jar {
        fn into(self) -> Cow<'a, [Cookie]> {
            Cow::Owned(self)
        }
    }

    impl<'a> IntoJar<'a> for &'a [Cookie] {
        fn into(self) -> Cow<'a, [Cookie]> {
            Cow::Borrowed(self)
        }
    }

    impl<'a> IntoJar<'a> for &'a Jar {
        fn into(self) -> Cow<'a, [Cookie]> {
            Cow::Borrowed(self)
        }
    }
}

impl<'a, Message> Webview<'a, Message> {
    pub fn new(source: impl Into<Source<'a>>) -> Self {
        Self {
            source: source.into(),
            width: Length::Fill,
            height: Length::Fill,
            headers: Cow::Owned(header::Map::default()),
            cookies: Cow::Owned(cookie::Jar::default()),
            on_navigate: |_| true,
            on_load: None,
            on_error: None,
            on_new_window: None,
            id: None,
            data_directory: None,
        }
    }

    pub fn id(mut self, id: impl Into<widget::Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    pub fn headers(mut self, headers: impl header::IntoMap<'a>) -> Self {
        self.headers = headers.into();
        self
    }

    pub fn cookies(mut self, cookies: impl cookie::IntoJar<'a>) -> Self {
        self.cookies = cookies.into();
        self
    }

    /// Sets the profile (data) directory of the webview.
    ///
    /// On Windows and Linux, this is also the directory that
    /// [`clear_all_browsing_data`] deletes, so set it there if you intend to
    /// use that function.
    pub fn data_directory(mut self, data_directory: impl Into<PathBuf>) -> Self {
        self.data_directory = Some(data_directory.into());
        self
    }

    pub fn on_navigate(mut self, on_navigate: fn(Url) -> bool) -> Self {
        self.on_navigate = on_navigate;
        self
    }

    pub fn on_load(mut self, on_load: impl Fn(Load) -> Message + 'a) -> Self {
        self.on_load = Some(Box::new(on_load));
        self
    }

    pub fn on_error(mut self, on_error: impl Fn(Error) -> Message + 'a) -> Self {
        self.on_error = Some(Box::new(on_error));
        self
    }

    /// Sets the handler for new window requests.
    ///
    /// When a new window is requested (e.g. via the [`window.open`] web API),
    /// it is denied and the requested URL is passed to the handler instead,
    /// so the application can decide what to do with it (e.g. load it in the
    /// same webview or open a new window).
    ///
    /// Without this handler, the default platform behavior applies.
    ///
    /// [`window.open`]: https://developer.mozilla.org/en-US/docs/Web/API/Window/open
    pub fn on_new_window(mut self, on_new_window: impl Fn(Url) -> Message + 'a) -> Self {
        self.on_new_window = Some(Box::new(on_new_window));
        self
    }
}

#[allow(clippy::large_enum_variant)]
enum State {
    New,
    Ready {
        webview: wry::WebView,
        source: Source<'static>,
        headers: header::Map,
        cookies: cookie::Jar,
        data_directory: Option<PathBuf>,
        bounds: Rectangle,
        loads: Rc<RefCell<Vec<Load>>>,
        new_windows: Arc<Mutex<Vec<Url>>>,
        #[cfg(target_os = "macos")]
        cursor: Rc<Cell<Option<String>>>,
        #[cfg(target_os = "macos")]
        interaction: mouse::Interaction,
    },
    Errored,
}

impl<'a, Message, Theme, Renderer> Widget<Message, Theme, Renderer> for Webview<'a, Message>
where
    Message: 'a,
    Renderer: crate::core::Renderer,
{
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::New)
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: self.height,
        }
    }

    fn layout(
        &mut self,
        _tree: &mut widget::Tree,
        _renderer: &Renderer,
        limits: &iced_core::layout::Limits,
    ) -> layout::Node {
        let size = limits.width(self.width).height(self.height).resolve(
            self.width,
            self.height,
            Size::ZERO,
        );

        layout::Node::new(size)
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(_)) = event {
            let state = tree.state.downcast_mut::<State>();
            let scale = renderer.scale().unwrap_or_default();

            match state {
                State::Errored => {
                    // Do nothing
                }
                State::Ready {
                    webview,
                    bounds,
                    source,
                    headers,
                    cookies,
                    data_directory,
                    ..
                } if *source == self.source
                    && headers == self.headers.as_ref()
                    && cookies == self.cookies.as_ref()
                    && data_directory == &self.data_directory =>
                {
                    let new_bounds = layout.bounds();

                    if *bounds != new_bounds {
                        let _ = webview.set_bounds(into_rect(new_bounds, scale.total()));
                        let _ = webview.zoom(f64::from(scale.application));

                        *bounds = new_bounds;
                    }
                }
                _ => {
                    let bounds = layout.bounds();
                    let loads = Rc::new(RefCell::new(Vec::new()));
                    let new_windows = Arc::new(Mutex::new(Vec::new()));
                    #[cfg(target_os = "macos")]
                    let cursor = Rc::new(Cell::new(None));

                    let mut context = wry::WebContext::new(self.data_directory.clone());
                    let mut webview = wry::WebViewBuilder::new_with_web_context(&mut context)
                        .with_headers(self.headers.clone().into_owned())
                        .with_navigation_handler({
                            let on_navigate = self.on_navigate;

                            move |url| {
                                let Ok(url) = Url::parse(&url) else {
                                    return false;
                                };

                                on_navigate(url)
                            }
                        })
                        .with_bounds(into_rect(bounds, scale.total()));

                    if self.on_load.is_some() {
                        let loads = loads.clone();
                        let waker = shell.waker().clone();

                        webview = webview.with_on_page_load_handler(move |event, url| {
                            let Ok(url) = Url::parse(&url) else {
                                return;
                            };

                            loads.borrow_mut().push(match event {
                                wry::PageLoadEvent::Started => Load::Started(url),
                                wry::PageLoadEvent::Finished => Load::Finished(url),
                            });

                            waker.wake();
                        });
                    }

                    if self.on_new_window.is_some() {
                        let new_windows = new_windows.clone();
                        let waker = shell.waker().clone();

                        webview = webview.with_new_window_req_handler(move |url, _features| {
                            // The handler runs on a separate thread on
                            // Windows, so the buffer is a `Mutex`.
                            if let Ok(url) = Url::parse(&url) {
                                new_windows.lock().unwrap().push(url);
                                waker.wake();
                            }

                            wry::NewWindowResponse::Deny
                        });
                    }

                    if let Some(user_agent) = self
                        .headers
                        .get(header::USER_AGENT)
                        .map(header::Value::to_str)
                        .and_then(Result::ok)
                    {
                        webview = webview.with_user_agent(user_agent);
                    }

                    #[cfg(target_os = "macos")]
                    let webview = webview
                        .with_initialization_script(CURSOR_TRACKING)
                        .with_ipc_handler({
                            let cursor = cursor.clone();

                            move |request| {
                                let _ = cursor.replace(Some(request.body().to_owned()));
                            }
                        });

                    let webview = match webview.build_as_child(&shell.window()) {
                        Ok(webview) => webview,
                        Err(error) => {
                            if let Some(on_error) = &self.on_error {
                                shell.publish(on_error(Arc::new(error)));
                            }

                            *state = State::Errored;
                            return;
                        }
                    };

                    for cookie in self.cookies.iter() {
                        let _ = webview.set_cookie(cookie);
                    }

                    let _ = webview.zoom(f64::from(scale.application));

                    let _ = match &self.source {
                        Source::Url(url) => webview.load_url(url),
                        Source::Html(html) => webview.load_html(html),
                    };

                    *state = State::Ready {
                        webview,
                        source: self.source.to_static(),
                        headers: self.headers.clone().into_owned(),
                        cookies: self.cookies.clone().into_owned(),
                        data_directory: self.data_directory.clone(),
                        bounds,
                        loads,
                        new_windows,
                        #[cfg(target_os = "macos")]
                        cursor,
                        #[cfg(target_os = "macos")]
                        interaction: mouse::Interaction::None,
                    };
                }
            }
        }

        #[cfg(target_os = "macos")]
        if let Event::Mouse(_) = event {
            let state = tree.state.downcast_mut::<State>();

            let State::Ready {
                cursor,
                interaction,
                ..
            } = state
            else {
                return;
            };

            if let Some(cursor) = cursor.take() {
                *interaction = match cursor.as_str() {
                    "pointer" => mouse::Interaction::Pointer,
                    "ew-resize" => mouse::Interaction::ResizingHorizontally,
                    "text" => mouse::Interaction::Text,
                    _ => mouse::Interaction::None,
                };
            }
        }

        if let Event::Waken = event {
            let state = tree.state.downcast_mut::<State>();

            let State::Ready {
                loads, new_windows, ..
            } = state
            else {
                return;
            };

            if let Some(on_load) = &self.on_load {
                for load in loads.borrow_mut().drain(..) {
                    shell.publish(on_load(load));
                }
            }

            if let Some(on_new_window) = &self.on_new_window {
                for url in new_windows.lock().unwrap().drain(..) {
                    shell.publish(on_new_window(url));
                }
            }
        }
    }

    fn draw(
        &self,
        _tree: &widget::Tree,
        _renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        // This is a no-op.
        // `wry` handles drawing for us in a child window
    }

    fn mouse_interaction(
        &self,
        _tree: &widget::Tree,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        #[cfg(target_os = "macos")]
        {
            if !_cursor.is_over(_layout.bounds()) {
                return mouse::Interaction::None;
            }

            let State::Ready { interaction, .. } = _tree.state.downcast_ref::<State>() else {
                return mouse::Interaction::None;
            };

            *interaction
        }

        #[cfg(not(target_os = "macos"))]
        mouse::Interaction::None
    }

    fn operate(
        &mut self,
        tree: &mut widget::Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        operation.custom(
            self.id.as_ref(),
            layout.bounds(),
            tree.state.downcast_mut::<State>() as _,
        );
    }
}

pub fn run(target: impl Into<widget::Id>, javascript: impl Into<String>) -> Task<String> {
    struct Run {
        target: widget::Id,
        javascript: String,
        sender: Option<oneshot::Sender<String>>,
    }

    impl<T> widget::Operation<T> for Run {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn widget::Operation<T>)) {
            if self.sender.is_some() {
                operate(self);
            }
        }

        fn custom(
            &mut self,
            id: Option<&widget::Id>,
            _bounds: Rectangle,
            state: &mut dyn std::any::Any,
        ) {
            use std::sync::Mutex;

            if id != Some(&self.target) {
                return;
            }

            let Some(State::Ready { webview, .. }) = state.downcast_ref::<State>() else {
                return;
            };

            let Some(sender) = self.sender.take() else {
                return;
            };

            let sender = Mutex::new(Some(sender));

            let _ = webview.evaluate_script_with_callback(&self.javascript, move |result| {
                let Some(sender) = sender.lock().ok().as_deref_mut().and_then(Option::take) else {
                    return;
                };

                let _ = sender.send(result);
            });
        }
    }

    let (sender, receiver) = oneshot::channel();

    let run = task::widget(Run {
        target: target.into(),
        javascript: javascript.into(),
        sender: Some(sender),
    });

    let receive = Task::future(async move {
        let Ok(result) = receiver.await else {
            return String::new();
        };

        result
    });

    Task::batch([run, receive])
}

/// Clears all browsing data (cookies, caches, local storage, ...) of the
/// profile stored at the given `data_directory`.
///
/// This does **not** require a live [`Webview`] in the widget tree: it
/// operates on the profile's data directly, so it can be called from
/// anywhere (e.g. a settings screen). Pass the same directory you configured
/// with [`Webview::data_directory`].
///
/// The returned task produces the result once the data has actually been
/// deleted:
///
/// - **Windows and Linux**: the data directory is deleted synchronously, so
///   the result is produced right away. The profile must be idle: while a
///   webview is still using it, its browser process holds the profile files
///   open (deletion then fails on Windows) and any data kept in memory would
///   be written back to disk.
/// - **macOS**: all webviews share the app-wide default WebKit data store
///   (which is also why [`Webview::data_directory`] has no effect there), so
///   the `data_directory` argument is ignored and that store is cleared
///   instead. The work is dispatched to the main queue, and the result is
///   produced once WebKit reports the removal is complete.
///
/// # Errors
///
/// On Windows and Linux, an error is produced when the data directory cannot
/// be deleted — typically because a webview is still using the profile. A
/// missing directory is not an error: the profile is already empty. On
/// macOS, the WebKit API does not report errors, so the result is `Ok` once
/// the removal is complete. An error is produced instead if the removal
/// never completes, e.g. because the application shuts down before the clear
/// can run on the main queue.
pub fn clear_all_browsing_data(data_directory: PathBuf) -> Task<Result<(), Error>> {
    let (sender, receiver) = oneshot::channel();

    #[cfg(target_os = "macos")]
    {
        use block2::RcBlock;
        use dispatch2::DispatchQueue;
        use objc2_foundation::{MainThreadMarker, NSDate};
        use objc2_web_kit::WKWebsiteDataStore;

        let _ = data_directory;

        // WebKit (and `wry`) require the main thread, while iced tasks
        // are not guaranteed to run on it, so dispatch the clear to the
        // main queue and report back through the oneshot channel.
        DispatchQueue::main().exec_async(move || {
            // `RcBlock` only wraps `Fn` closures, so store the sender in
            // a `Cell` and take it out on the block's single invocation.
            let sender = Cell::new(Some(sender));
            let done = RcBlock::new(move || {
                if let Some(sender) = sender.take() {
                    let _ = sender.send(Ok(()));
                }
            });

            // Safety: the main queue is executed on the main thread, and
            // the calls target the app-wide default data store.
            unsafe {
                let mtm =
                    MainThreadMarker::new().expect("the main queue is executed on the main thread");
                let store = WKWebsiteDataStore::defaultDataStore(mtm);
                let data_types = WKWebsiteDataStore::allWebsiteDataTypes(mtm);
                let since = NSDate::dateWithTimeIntervalSince1970(0.0);

                store.removeDataOfTypes_modifiedSince_completionHandler(&data_types, &since, &done);
            }
        });
    }

    #[cfg(not(target_os = "macos"))]
    {
        let result = match std::fs::remove_dir_all(&data_directory) {
            Ok(()) => Ok(()),
            // No profile yet, so nothing to clear.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        };

        let _ = sender.send(result);
    }

    Task::future(async move {
        match receiver.await {
            Ok(result) => result.map_err(wry::Error::Io).map_err(Arc::new),
            // The sender was dropped without sending, e.g. because the
            // application shut down before the clear could run: report a
            // failure.
            Err(_) => Err(Arc::new(wry::Error::Io(std::io::Error::other(
                "clearing the browsing data was cancelled before it completed",
            )))),
        }
    })
}

impl<'a, Message, Theme, Renderer> From<Webview<'a, Message>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Renderer: crate::core::Renderer,
{
    fn from(webview: Webview<'a, Message>) -> Self {
        Element::new(webview)
    }
}

fn into_rect(bounds: Rectangle, scale_factor: f32) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::Position::Physical(wry::dpi::PhysicalPosition::new(
            (bounds.x * scale_factor) as i32,
            (bounds.y * scale_factor) as i32,
        )),
        size: wry::dpi::Size::Physical(wry::dpi::PhysicalSize::new(
            (bounds.width * scale_factor) as u32,
            (bounds.height * scale_factor) as u32,
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Load {
    Started(Url),
    Finished(Url),
}

#[cfg(target_os = "macos")]
const CURSOR_TRACKING: &str = r#"
function getEffectiveCursor(el) {
    let current = el;

    while (current) {
        // Explicit link detection
        if (current.closest && current.closest("a[href]")) {
            return "pointer";
        }

        if (current.closest && current.closest("input")) {
            return "text";
        }

        const style = getComputedStyle(current);
        if (style.cursor && style.cursor !== "auto") {
            return style.cursor;
        }

        current = current.parentElement;
    }

    return "default";
}

document.addEventListener("mouseover", (e) => {
    const cursor = getEffectiveCursor(e.target);
    window.ipc.postMessage(cursor);
});
"#;
