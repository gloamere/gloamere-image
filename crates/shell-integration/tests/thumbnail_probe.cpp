// Use SDK interfaces so a Rust vtable error cannot be mirrored by the test.
#include <windows.h>
#include <thumbcache.h>
#include <propsys.h>
#include <cstdio>
#include <cstdlib>
#include <initializer_list>

static const GUID CLSID_THUMB = {
    0x6f3a1c71, 0x7c1e, 0x4d2b, {0x9e, 0x52, 0x3b, 0x9e, 0x4c, 0x8a, 0x1d, 0x07}};

static void check(bool condition, const char* label) {
    if (!condition) {
        std::printf("failed: %s\n", label);
        std::exit(1);
    }
}

static LONG WINAPI crash(EXCEPTION_POINTERS* exception) {
    std::printf("exception=%08lx address=%p\n",
        exception->ExceptionRecord->ExceptionCode,
        exception->ExceptionRecord->ExceptionAddress);
    return EXCEPTION_EXECUTE_HANDLER;
}

int main() {
    SetUnhandledExceptionFilter(crash);
    setvbuf(stdout, nullptr, _IONBF, 0);
    check(SUCCEEDED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED)), "CoInitializeEx");
    HMODULE module = LoadLibraryW(L"gloamere_shell.dll");
    check(module != nullptr, "LoadLibrary");
    using GetClass = HRESULT(STDAPICALLTYPE*)(REFCLSID, REFIID, void**);
    using CanUnload = HRESULT(STDAPICALLTYPE*)();
    auto get_class = reinterpret_cast<GetClass>(GetProcAddress(module, "DllGetClassObject"));
    auto can_unload = reinterpret_cast<CanUnload>(GetProcAddress(module, "DllCanUnloadNow"));
    check(get_class && can_unload, "DLL exports");
    IClassFactory* factory = nullptr;
    check(get_class(CLSID_THUMB, IID_IClassFactory, reinterpret_cast<void**>(&factory)) == S_OK, "DllGetClassObject");
    std::puts("factory created");
    IInitializeWithFile* init = nullptr;
    check(factory->CreateInstance(nullptr, IID_IInitializeWithFile, reinterpret_cast<void**>(&init)) == S_OK, "CreateInstance");
    check(init->Initialize(L"sample.bmp", STGM_READ) == S_OK, "Initialize");
    IThumbnailProvider* provider = nullptr;
    check(init->QueryInterface(IID_IThumbnailProvider, reinterpret_cast<void**>(&provider)) == S_OK, "QueryInterface thumbnail");
    std::puts("initialized; requesting thumbnail");
    HBITMAP bitmap = nullptr;
    WTS_ALPHATYPE alpha = WTSAT_UNKNOWN;
    DWORD started = GetTickCount();
    check(provider->GetThumbnail(96, &bitmap, &alpha) == S_OK && bitmap, "GetThumbnail");
    BITMAP info = {};
    check(GetObjectW(bitmap, sizeof(info), &info) == sizeof(info), "GetObject");
    std::printf("ok bitmap=%ldx%ld bpp=%u alpha=%d elapsed_ms=%lu\n",
        info.bmWidth, info.bmHeight, info.bmBitsPixel, static_cast<int>(alpha), GetTickCount() - started);
    check(info.bmWidth == 96 && info.bmHeight == 72 && info.bmBitsPixel == 32, "bitmap geometry and depth");
    check(alpha == WTSAT_ARGB, "alpha contract");
    check(info.bmBits != nullptr, "DIB section pixels");
    auto pixels = static_cast<const unsigned char*>(info.bmBits);
    check(pixels[0] == 19 && pixels[1] == 45 && pixels[2] == 201 && pixels[3] == 255, "BGRA pixels");
    DeleteObject(bitmap);

    bitmap = nullptr;
    check(provider->GetThumbnail(512, &bitmap, &alpha) == S_OK && bitmap, "large thumbnail request");
    check(GetObjectW(bitmap, sizeof(info), &info) == sizeof(info), "large bitmap info");
    check(info.bmWidth > 0 && info.bmWidth <= 256 && info.bmHeight > 0 && info.bmHeight <= 256 && info.bmBitsPixel == 32, "bounded large thumbnail");
    DeleteObject(bitmap);

    IThumbnailProvider* failure_provider = nullptr;
    check(factory->CreateInstance(nullptr, IID_IThumbnailProvider, reinterpret_cast<void**>(&failure_provider)) == S_OK, "create uninitialized thumbnail");
    bitmap = reinterpret_cast<HBITMAP>(1);
    check(FAILED(failure_provider->GetThumbnail(96, &bitmap, &alpha)) && !bitmap, "uninitialized provider returns no bitmap");
    IInitializeWithFile* failure_init = nullptr;
    check(failure_provider->QueryInterface(IID_IInitializeWithFile, reinterpret_cast<void**>(&failure_init)) == S_OK, "initialize failure fixture");
    for (auto path : {L"missing.bmp", L"invalid.bmp"}) {
        check(failure_init->Initialize(path, STGM_READ) == S_OK, "initialize negative case");
        bitmap = reinterpret_cast<HBITMAP>(1);
        check(FAILED(failure_provider->GetThumbnail(96, &bitmap, &alpha)) && !bitmap, "invalid image returns no bitmap");
    }
    failure_init->Release();
    failure_provider->Release();

    IUnknown *first = nullptr, *second = nullptr;
    check(init->QueryInterface(IID_IUnknown, reinterpret_cast<void**>(&first)) == S_OK, "initializer identity");
    check(provider->QueryInterface(IID_IUnknown, reinterpret_cast<void**>(&second)) == S_OK, "thumbnail identity");
    check(first == second, "stable IUnknown identity");
    first->Release();
    second->Release();
    IInitializeWithFile* roundtrip = nullptr;
    check(provider->QueryInterface(IID_IInitializeWithFile, reinterpret_cast<void**>(&roundtrip)) == S_OK, "reverse QueryInterface");
    roundtrip->Release();
    void* unsupported = reinterpret_cast<void*>(1);
    check(provider->QueryInterface(IID_IClassFactory, &unsupported) == E_NOINTERFACE && !unsupported, "unsupported interface");
    check(can_unload() == S_FALSE, "live objects prevent unload");
    check(factory->LockServer(TRUE) == S_OK, "LockServer");
    provider->Release();
    init->Release();
    check(can_unload() == S_FALSE, "factory prevents unload");
    check(factory->LockServer(FALSE) == S_OK, "UnlockServer");
    factory->Release();
    check(can_unload() == S_OK, "released objects allow unload");
    FreeLibrary(module);
    CoUninitialize();
    return 0;
}
