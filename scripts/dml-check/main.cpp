// Runs LaMa on DirectML with Windows' software graphics adapter (WARP), so that
// the CI can tell whether every operation of the model is accepted by DirectML
// without a graphics card. Usage: dml-check <model.onnx> [model2.onnx …]
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <wrl/client.h>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <vector>
#include <DirectML.h>
#include <onnxruntime_cxx_api.h>
#include <dml_provider_factory.h>

using Microsoft::WRL::ComPtr;

static void ok(HRESULT hr, const char* what) {
  if (FAILED(hr)) {
    printf("%s : 0x%08lx\n", what, (unsigned long)hr);
    exit(3);
  }
}

static std::vector<float> run(Ort::Session& s, std::vector<float>& rgb, std::vector<float>& mask, double& seconds) {
  auto mem = Ort::MemoryInfo::CreateCpu(OrtArenaAllocator, OrtMemTypeDefault);
  const int64_t a[] = {1, 3, 512, 512}, b[] = {1, 1, 512, 512};
  Ort::Value in[] = {Ort::Value::CreateTensor<float>(mem, rgb.data(), rgb.size(), a, 4), Ort::Value::CreateTensor<float>(mem, mask.data(), mask.size(), b, 4)};
  const char* names[] = {"image", "mask"};
  const char* outs[] = {"output"};
  auto t = std::chrono::steady_clock::now();
  auto r = s.Run(Ort::RunOptions{nullptr}, names, in, 2, outs, 1);
  seconds = std::chrono::duration<double>(std::chrono::steady_clock::now() - t).count();
  const float* p = r[0].GetTensorData<float>();
  return std::vector<float>(p, p + 3 * 512 * 512);
}

int wmain(int argc, wchar_t** argv) {
  ComPtr<IDXGIFactory4> factory;
  ok(CreateDXGIFactory2(0, IID_PPV_ARGS(&factory)), "DXGI");
  ComPtr<IDXGIAdapter> warp;
  ok(factory->EnumWarpAdapter(IID_PPV_ARGS(&warp)), "WARP");
  ComPtr<ID3D12Device> device;
  ok(D3D12CreateDevice(warp.Get(), D3D_FEATURE_LEVEL_11_0, IID_PPV_ARGS(&device)), "D3D12");
  D3D12_COMMAND_QUEUE_DESC qd = {};
  qd.Type = D3D12_COMMAND_LIST_TYPE_DIRECT;
  ComPtr<ID3D12CommandQueue> queue;
  ok(device->CreateCommandQueue(&qd, IID_PPV_ARGS(&queue)), "file de commandes");
  ComPtr<IDMLDevice> dml;
  ok(DMLCreateDevice(device.Get(), DML_CREATE_DEVICE_FLAG_NONE, IID_PPV_ARGS(&dml)), "DirectML");

  std::vector<float> mask(512 * 512, 0.f), rgb(3 * 512 * 512);
  for (int y = 0; y < 512; y++)
    for (int x = 0; x < 512; x++) {
      const bool hole = y < 60 || (x > 150 && x < 300 && y > 200 && y < 330);
      mask[y * 512 + x] = hole ? 1.f : 0.f;
      for (int c = 0; c < 3; c++) rgb[(c * 512 + y) * 512 + x] = hole ? 0.f : 0.5f + 0.3f * sinf(x * 0.05f * (c + 1)) * cosf(y * 0.03f);
    }

  Ort::Env env(ORT_LOGGING_LEVEL_WARNING, "dml-check");
  const OrtDmlApi* api = nullptr;
  Ort::ThrowOnError(Ort::GetApi().GetExecutionProviderApi("DML", ORT_API_VERSION, reinterpret_cast<const void**>(&api)));
  int failed = 0;
  for (int i = 1; i < argc; i++) {
    printf("== %ls\n", argv[i]);
    fflush(stdout);
    try {
      double s1, s2;
      Ort::SessionOptions cpu;
      Ort::Session a(env, argv[i], cpu);
      auto ref = run(a, rgb, mask, s1);
      Ort::SessionOptions so;
      so.DisableMemPattern();
      so.SetExecutionMode(ORT_SEQUENTIAL);
      Ort::ThrowOnError(api->SessionOptionsAppendExecutionProvider_DML1(so, dml.Get(), queue.Get()));
      Ort::Session b(env, argv[i], so);
      auto got = run(b, rgb, mask, s2);
      float worst = 0;
      for (size_t k = 0; k < got.size(); k++) worst = (std::max)(worst, std::isfinite(got[k]) ? std::fabs(got[k] - ref[k]) : 1e9f);
      printf("processeur %.1f s, DirectML %.1f s, ecart maximal %.3f / 255\n", s1, s2, worst);
      if (worst > 3.f) failed++;
    } catch (const std::exception& e) {
      printf("ECHEC : %s\n", e.what());
      failed++;
    }
    fflush(stdout);
  }
  return failed ? 1 : 0;
}
