// Stands in for Hugin's OpenGL remapping, which nona only uses with --gpu.
#include <string>
#include <vector>
#include <vigra/diff2d.hxx>
#include <vigra_ext/ImageTransformsGPU.h>

namespace vigra_ext {
void SetGPUDebugMessages(const bool) {}
bool transformImageGPUIntern(const std::string&, const std::string&, const int, const std::string&, const std::vector<double>&, const std::vector<double>&,
                             const vigra::Diff2D, const void* const, const int, const int, const int, const int, const void* const, const int,
                             const vigra::Diff2D, const vigra::Diff2D, void* const, const int, const int, const int, const int, void* const, const int, const bool) {
    return false;
}
}  // namespace vigra_ext
