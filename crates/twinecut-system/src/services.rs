//! macOS: the entry of the application in the menu Services, which Finder shows for files. What it is
//! called stands in the `Info.plist` of the application.
#![expect(unsafe_code, reason = "the menu calls a method of an object of AppKit")]

use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSPasteboard};
use objc2_foundation::{NSArray, NSString, NSURL};

type Handler = Box<dyn Fn(Vec<PathBuf>)>;

define_class!(
    // SAFETY: NSObject has no rules for what is made of it, and `Provider` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Handler]
    struct Provider;

    impl Provider {
        // SAFETY: these are the types with which a service is called.
        #[unsafe(method(packItems:userData:error:))]
        fn pack_items(
            &self,
            board: &NSPasteboard,
            _data: Option<&NSString>,
            _error: *mut *mut NSString,
        ) {
            let paths = files_on(board);
            if !paths.is_empty() {
                (self.ivars())(paths);
            }
        }
    }
);

fn files_on(board: &NSPasteboard) -> Vec<PathBuf> {
    let classes = NSArray::from_slice(&[NSURL::class()]);
    // SAFETY: the array holds a class that can be read, and there are no options.
    let found = unsafe { board.readObjectsForClasses_options(&classes, None) };
    let urls = found.iter().flat_map(|found| found.iter());
    urls.filter_map(|url| url.downcast::<NSURL>().ok())
        .filter(|url| url.isFileURL())
        .filter_map(|url| url.path())
        .map(|path| PathBuf::from(path.to_string()))
        .collect()
}

/// Calls `handler` with the files for which the service was chosen. Does nothing outside of the main
/// thread.
pub fn offer_packing(handler: impl Fn(Vec<PathBuf>) + 'static) {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let provider = Provider::alloc(main).set_ivars(Box::new(handler));
    // SAFETY: this is how an NSObject is made.
    let provider: Retained<Provider> = unsafe { msg_send![super(provider), init] };
    // SAFETY: the object has the method that the `Info.plist` names.
    unsafe { NSApplication::sharedApplication(main).setServicesProvider(Some(&provider)) };
    // AppKit does not keep it, and it is needed as long as the program runs.
    let _: *mut Provider = Retained::into_raw(provider);
}
