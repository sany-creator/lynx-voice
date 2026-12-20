#include "service.h"
#include <cstdio>

// Registration is machine-wide. Profile activation belongs to the interactive
// user and must be run separately, without elevating the dictation process.
HRESULT profile(const wchar_t *cmd) {
    ComPtr<ITfInputProcessorProfileMgr> mgr;
    CHECK(CoCreateInstance(CLSID_TF_InputProcessorProfiles, nullptr, CLSCTX_INPROC_SERVER,
                           IID_PPV_ARGS(&mgr)));
    if (!wcscmp(cmd, L"enable")) {
        CHECK(mgr->ActivateProfile(
            TF_PROFILETYPE_INPUTPROCESSOR, language, service_id, profile_id, nullptr,
            TF_IPPMF_FORSESSION | TF_IPPMF_ENABLEPROFILE | TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE));
    } else if (!wcscmp(cmd, L"disable")) {
        return mgr->DeactivateProfile(TF_PROFILETYPE_INPUTPROCESSOR, language, service_id,
                                      profile_id, nullptr,
                                      TF_IPPMF_FORSESSION | TF_IPPMF_DISABLEPROFILE);
    } else if (wcscmp(cmd, L"status"))
        return E_INVALIDARG;
    TF_INPUTPROCESSORPROFILE item{};
    CHECK(mgr->GetProfile(TF_PROFILETYPE_INPUTPROCESSOR, language, service_id, profile_id, nullptr,
                          &item));
    if (item.clsid != service_id)
        return HRESULT_FROM_WIN32(ERROR_NOT_FOUND);
    printf("registered=1 enabled=%d active=%d\n", !!(item.dwFlags & TF_IPP_FLAG_ENABLED),
           !!(item.dwFlags & TF_IPP_FLAG_ACTIVE));
    return (item.dwFlags & TF_IPP_FLAG_ACTIVE) ? S_OK : S_FALSE;
}
int wmain(int argc, wchar_t **argv) {
    HRESULT hr = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    if (SUCCEEDED(hr)) {
        hr = profile(argc == 2 ? argv[1] : L"status");
        CoUninitialize();
    }
    if (FAILED(hr))
        fprintf(stderr, "Lynx Voice TSF: 0x%08lx\n", hr);
    return hr == S_OK ? 0 : hr == S_FALSE ? 2 : 1;
}
