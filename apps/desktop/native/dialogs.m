#import <AppKit/AppKit.h>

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
