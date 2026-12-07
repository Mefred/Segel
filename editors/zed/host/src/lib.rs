use zed_extension_api as zed;

struct SegelExtension;

impl zed::Extension for SegelExtension {
    fn new() -> Self {
        Self
    }
}

zed::register_extension!(SegelExtension);
