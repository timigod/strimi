#import <AppKit/AppKit.h>

void strimi_wake(void);

static uint64_t copy_text(NSString *text, char *out, size_t cap) {
    NSData *data = [text dataUsingEncoding:NSUTF8StringEncoding];
    if (!data || data.length > cap) return 0;
    [data getBytes:out length:data.length];
    return data.length;
}

uint64_t strimi_pick(bool folder, char *out, size_t cap) {
    @autoreleasepool {
        NSOpenPanel *panel = [NSOpenPanel openPanel];
        panel.canChooseFiles = !folder;
        panel.canChooseDirectories = folder;
        return [panel runModal] == NSModalResponseOK ? copy_text(panel.URL.path, out, cap) : 0;
    }
}

uint64_t strimi_password(char *out, size_t cap) {
    @autoreleasepool {
        NSAlert *prompt = [NSAlert new];
        prompt.messageText = @"Server password";
        [prompt addButtonWithTitle:@"Sign in"];
        [prompt addButtonWithTitle:@"Cancel"];
        NSSecureTextField *field = [[NSSecureTextField alloc] initWithFrame:NSMakeRect(0, 0, 280, 28)];
        prompt.accessoryView = field;
        prompt.window.initialFirstResponder = field;
        return [prompt runModal] == NSAlertFirstButtonReturn ? copy_text(field.stringValue, out, cap) : 0;
    }
}

// A clear view over the window that takes dropped files and nothing else.
static NSString *dropped;

@interface StrimiDrop : NSView
@end

@implementation StrimiDrop
- (NSView *)hitTest:(NSPoint)point { (void)point; return nil; }
- (NSURL *)fileIn:(id<NSDraggingInfo>)sender {
    NSArray *found = [sender.draggingPasteboard readObjectsForClasses:@[NSURL.class]
        options:@{NSPasteboardURLReadingFileURLsOnlyKey: @YES}];
    return found.firstObject;
}
- (NSDragOperation)draggingEntered:(id<NSDraggingInfo>)sender {
    return [self fileIn:sender] ? NSDragOperationCopy : NSDragOperationNone;
}
- (BOOL)performDragOperation:(id<NSDraggingInfo>)sender {
    NSURL *file = [self fileIn:sender];
    if (!file) return NO;
    dropped = [file.path copy];
    strimi_wake();
    return YES;
}
@end

void strimi_accept_drops(void) {
    static __weak NSWindow *ready;
    NSWindow *window = ready;
    if (window) return;
    for (NSWindow *each in NSApp.windows) {
        if (!each.visible || !each.contentView || ![each.title isEqualToString:@"Strimi"]) continue;
        StrimiDrop *drop = [[StrimiDrop alloc] initWithFrame:each.contentView.bounds];
        drop.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
        [drop registerForDraggedTypes:@[NSPasteboardTypeFileURL]];
        [each.contentView addSubview:drop];
        ready = each;
        return;
    }
}

uint64_t strimi_dropped(char *out, size_t cap) {
    @autoreleasepool {
        uint64_t n = dropped ? copy_text(dropped, out, cap) : 0;
        dropped = nil;
        return n;
    }
}

// The system typeface is already right on a Mac.
uint64_t strimi_font(uint64_t weight, char *out, size_t cap) {
    (void)weight; (void)out; (void)cap;
    return 0;
}

bool strimi_launch_browser(const char *url) {
    @autoreleasepool {
        NSURL *page = [NSURL URLWithString:[NSString stringWithUTF8String:url]];
        return page && [NSWorkspace.sharedWorkspace openURL:page];
    }
}

bool strimi_browser_failed(void) { return false; }
