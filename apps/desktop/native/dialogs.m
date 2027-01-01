#import <AppKit/AppKit.h>

static uint64_t copy_text(NSString *text, char *out, size_t cap) {
    NSData *data = [text dataUsingEncoding:NSUTF8StringEncoding];
    if (!data || data.length > cap) return 0;
    [data getBytes:out length:data.length];
    return data.length;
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
