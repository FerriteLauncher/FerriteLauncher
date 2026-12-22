/*
 * Lets programs linked against nixpkgs' glibc also start with older ones.
 *
 * glibc gives a function a new version when its behaviour changes in a
 * corner, and a program asks for the newest version there was when it was
 * linked. Ferrite asks for a handful of these, which alone would make it
 * need a glibc newer than most distributions have. The linker is told to
 * call __wrap_X below in place of each such X (its --wrap option), and
 * these pass on to the version that every glibc has. The maths functions
 * differ in how they set errno, and the __isoc23_ ones in also reading 0b
 * as binary.
 *
 * default.nix names the functions to the linker, and its `portable` package
 * fails when a program still needs a newer glibc.
 */
#include <stdarg.h>

#if defined(__x86_64__)
#define FIRST "GLIBC_2.2.5"
#elif defined(__aarch64__)
#define FIRST "GLIBC_2.17"
#else
#error "the first glibc version of this processor is not known here"
#endif

#define USE_OLD(result, name, old, parameters, arguments)                      \
    extern result old_##name parameters;                                       \
    __asm__(".symver old_" #name ", " #old "@" FIRST);                         \
    result __wrap_##name parameters { return old_##name arguments; }

USE_OLD(float, acosf, acosf, (float x), (x))
USE_OLD(float, acoshf, acoshf, (float x), (x))
USE_OLD(float, asinf, asinf, (float x), (x))
USE_OLD(float, atan2f, atan2f, (float y, float x), (y, x))
USE_OLD(float, coshf, coshf, (float x), (x))
USE_OLD(float, hypotf, hypotf, (float x, float y), (x, y))
USE_OLD(float, sinhf, sinhf, (float x), (x))
USE_OLD(double, cosh, cosh, (double x), (x))
USE_OLD(double, sinh, sinh, (double x), (x))

USE_OLD(long, __isoc23_strtol, strtol, (const char *s, char **end, int base), (s, end, base))
USE_OLD(unsigned long, __isoc23_strtoul, strtoul, (const char *s, char **end, int base), (s, end, base))

extern int __isoc99_vsscanf(const char *s, const char *format, va_list values);
int __wrap___isoc23_sscanf(const char *s, const char *format, ...)
{
    va_list values;
    va_start(values, format);
    int count = __isoc99_vsscanf(s, format, values);
    va_end(values);
    return count;
}
