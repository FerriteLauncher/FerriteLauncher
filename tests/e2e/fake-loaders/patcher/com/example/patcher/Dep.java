package com.example.patcher;

// Lives in a separate jar that the installer profile downloads, to check
// that processor class paths are assembled.
public class Dep {
    public static void check() {}
}
