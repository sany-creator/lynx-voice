#include "service.h"
#include <strsafe.h>

namespace {
HRESULT key_path(wchar_t (&key)[128]) {
    wchar_t guid[40];
    if (!StringFromGUID2(service_id, guid, 40))
        return E_FAIL;
    return StringCchPrintfW(key, 128, L"SOFTWARE\\Classes\\CLSID\\%s", guid);
}
HRESULT register_service() {
    wchar_t path[MAX_PATH], key[128];
    DWORD len = GetModuleFileNameW(instance, path, MAX_PATH);
    if (!len || len >= MAX_PATH)
        return E_FAIL;
    CHECK(key_path(key));
    CHECK(HRESULT_FROM_WIN32(
        RegSetKeyValueW(HKEY_LOCAL_MACHINE, key, nullptr, REG_SZ, title, sizeof(title))));
    CHECK(StringCchCatW(key, 128, L"\\InprocServer32"));
    CHECK(HRESULT_FROM_WIN32(RegSetKeyValueW(HKEY_LOCAL_MACHINE, key, nullptr, REG_SZ, path,
                                             (len + 1) * sizeof(wchar_t))));
    CHECK(HRESULT_FROM_WIN32(RegSetKeyValueW(HKEY_LOCAL_MACHINE, key, L"ThreadingModel", REG_SZ,
                                             L"Apartment", sizeof(L"Apartment"))));
    ComPtr<ITfInputProcessorProfiles> profiles;
    CHECK(CoCreateInstance(CLSID_TF_InputProcessorProfiles, nullptr, CLSCTX_INPROC_SERVER,
                           IID_PPV_ARGS(&profiles)));
    CHECK(profiles->Register(service_id));
    CHECK(profiles->AddLanguageProfile(service_id, language, profile_id, title,
                                       ARRAYSIZE(title) - 1, nullptr, 0, 0));
    ComPtr<ITfCategoryMgr> categories;
    CHECK(CoCreateInstance(CLSID_TF_CategoryMgr, nullptr, CLSCTX_INPROC_SERVER,
                           IID_PPV_ARGS(&categories)));
    CHECK(categories->RegisterCategory(service_id, GUID_TFCAT_TIP_SPEECH, service_id));
    return categories->RegisterCategory(service_id, GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
                                        service_id);
}
} // namespace
STDAPI DllUnregisterServer() {
    wchar_t key[128];
    CHECK(key_path(key));
    ComPtr<ITfCategoryMgr> categories;
    CHECK(CoCreateInstance(CLSID_TF_CategoryMgr, nullptr, CLSCTX_INPROC_SERVER,
                           IID_PPV_ARGS(&categories)));
    categories->UnregisterCategory(service_id, GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER, service_id);
    categories->UnregisterCategory(service_id, GUID_TFCAT_TIP_SPEECH, service_id);
    ComPtr<ITfInputProcessorProfiles> profiles;
    CHECK(CoCreateInstance(CLSID_TF_InputProcessorProfiles, nullptr, CLSCTX_INPROC_SERVER,
                           IID_PPV_ARGS(&profiles)));
    HRESULT hr = profiles->Unregister(service_id);
    auto rc = RegDeleteTreeW(HKEY_LOCAL_MACHINE, key);
    if (rc != ERROR_FILE_NOT_FOUND && rc != ERROR_SUCCESS)
        return HRESULT_FROM_WIN32(rc);
    return hr;
}
STDAPI DllRegisterServer() {
    HRESULT hr = register_service();
    if (FAILED(hr) && hr != E_ACCESSDENIED)
        DllUnregisterServer();
    return hr;
}
