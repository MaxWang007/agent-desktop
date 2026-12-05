#import "../../crates/macos/src/system/launch_bridge.m"

static void require(bool condition, const char *message) {
    if (!condition) {
        fprintf(stderr, "launch_display_name_test: %s\n", message);
        exit(1);
    }
}

int main(void) {
    @autoreleasepool {
        NSString *spanish = applicationPathForDisplayName(@"calculadora");
        require([spanish isEqualToString:@"/System/Applications/Calculator.app"],
                "the translated name resolves in a Spanish locale");
        require(applicationPathForDisplayName(@"No Such Application Name") == nil,
                "an unknown name resolves to nothing");
        NSString *english = applicationPathForDisplayName(@"Calculator");
        require(english == nil || [english hasSuffix:@"/Calculator.app"],
                "the English name never resolves to another bundle");
    }
    return 0;
}
