// The view and its Rust owner both live on AppKit's main thread.
#import <WebKit/WebKit.h>

typedef void (*PreviewEvent)(void *, int, int);

@interface IntesomniaPreview : WKWebView <WKNavigationDelegate>
@property(nonatomic) BOOL initialNavigation;
@property(nonatomic) BOOL imagePreview;
@property(nonatomic) PreviewEvent event;
@property(nonatomic) void *context;
@end

@implementation IntesomniaPreview
// Only the document supplied by Intesomnia can navigate this view. This
// excludes links, form submissions, meta refreshes and subframes.
- (void)webView:(WKWebView *)view decidePolicyForNavigationAction:(WKNavigationAction *)action
    decisionHandler:(void (^)(WKNavigationActionPolicy))decide {
    BOOL allow = self.initialNavigation && action.targetFrame.isMainFrame &&
                 action.navigationType == WKNavigationTypeOther;
    if (allow) self.initialNavigation = NO;
    decide(allow ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}

- (void)failed {
    if (self.event) self.event(self.context, 0, 0);
}

- (void)webView:(WKWebView *)view didFailNavigation:(WKNavigation *)navigation
      withError:(NSError *)error {
    if (error.code != NSURLErrorCancelled) [self failed];
}

- (void)webView:(WKWebView *)view didFailProvisionalNavigation:(WKNavigation *)navigation
      withError:(NSError *)error {
    if (error.code != NSURLErrorCancelled) [self failed];
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)view {
    [self failed];
}

- (void)webView:(WKWebView *)view didFinishNavigation:(WKNavigation *)navigation {
    if (!self.imagePreview) return;
    // Only inspect our own one-image wrapper. Page JavaScript remains disabled.
    [view evaluateJavaScript:@"[document.images[0].naturalWidth, document.images[0].naturalHeight]"
           completionHandler:^(NSArray *size, NSError *error) {
        if (error) { [self failed]; return; }
        if (self.event) self.event(self.context, [size[0] intValue], [size[1] intValue]);
    }];
}
@end

void *intesomnia_web_create(NSView *parent, const void *html, size_t length, const char *base,
                            int image, PreviewEvent event, void *context) {
    WKWebViewConfiguration *config = [WKWebViewConfiguration new];
    config.websiteDataStore = [WKWebsiteDataStore nonPersistentDataStore];
    if (@available(macOS 11.0, *)) {
        config.defaultWebpagePreferences.allowsContentJavaScript = NO;
    } else {
        return NULL;
    }
    config.mediaTypesRequiringUserActionForPlayback = WKAudiovisualMediaTypeAll;
    IntesomniaPreview *view = [[IntesomniaPreview alloc] initWithFrame:parent.bounds configuration:config];
    if (!view) return NULL;
    view.hidden = YES;
    view.navigationDelegate = view;
    view.initialNavigation = YES;
    view.imagePreview = image;
    view.event = event;
    view.context = context;
    [parent addSubview:view];
    NSString *source = [[NSString alloc] initWithBytes:html length:length encoding:NSUTF8StringEncoding];
    NSURL *url = base ? [NSURL URLWithString:[NSString stringWithUTF8String:base]] : nil;
    [view loadHTMLString:source baseURL:url];
    return (__bridge_retained void *)view;
}

void intesomnia_web_layout(void *handle, double x, double y, double w, double h, int dark) {
    IntesomniaPreview *view = (__bridge IntesomniaPreview *)handle;
    NSView *parent = view.superview;
    if (w <= 0 || h <= 0) {
        view.hidden = YES;
        return;
    }
    if (!parent.isFlipped) y = NSHeight(parent.bounds) - y - h;
    NSRect frame = NSMakeRect(x, y, w, h);
    if (!NSEqualRects(frame, view.frame)) view.frame = frame;
    NSAppearance *appearance = [NSAppearance appearanceNamed:dark ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua];
    if (view.appearance != appearance) view.appearance = appearance;
    view.hidden = NO;
}

void intesomnia_web_destroy(void *handle) {
    IntesomniaPreview *view = (__bridge_transfer IntesomniaPreview *)handle;
    view.event = NULL;
    view.navigationDelegate = nil;
    [view stopLoading];
    [view removeFromSuperview];
}

#if CAPTURE
// GPUI's offscreen Metal texture excludes native child views. Capture the
// visible WebKit viewport at backing resolution for the same frame.
typedef void (*Snapshot)(void *, const void *, size_t, int, int);
void intesomnia_web_snapshot(NSView *parent, Snapshot done, void *context) {
    for (NSView *child in parent.subviews) {
        if (![child isKindOfClass:IntesomniaPreview.class] || child.hidden) continue;
        NSRect rect = [parent convertRectToBacking:child.frame];
        CGFloat y = parent.isFlipped ? rect.origin.y :
            NSHeight([parent convertRectToBacking:parent.bounds]) - NSMaxY(rect);
        [(WKWebView *)child takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *image, NSError *error) {
            if (error) NSLog(@"Intesomnia preview capture failed: %@", error);
            NSBitmapImageRep *bitmap = image ? [NSBitmapImageRep imageRepWithData:image.TIFFRepresentation] : nil;
            NSData *png = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
            done(context, png.bytes, png.length, lround(rect.origin.x), lround(y));
        }];
        return;
    }
    done(context, NULL, 0, 0, 0);
}
#endif
