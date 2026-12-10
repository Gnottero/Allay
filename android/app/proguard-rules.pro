# UniFFI's bindings reach the Rust library through JNA, by reflection.
-keep class com.sun.jna.** { *; }
-keep class uniffi.** { *; }
-dontwarn java.awt.**
# JNA reads each Structure's field order from this annotation; R8 drops
# annotations unless told to keep them.
-keepattributes *Annotation*
