// SPDX-License-Identifier: MIT OR Apache-2.0
// A single-file, offline decoder process. The Rust owner supplies immutable input,
// owns its private output directory and enforces cancellation/time/memory limits.
#include <libheif/heif.h>
#include <cstdint>
#include <cstdio>
#include <memory>
#include <stdexcept>
#include <vector>

static constexpr std::uint64_t max_input = 64ull * 1024 * 1024;
static constexpr std::uint64_t max_pixels = 16000000;
static constexpr std::size_t max_icc = 4 * 1024 * 1024;

static void check(heif_error error) {
    if (error.code != heif_error_Ok) {
        throw std::runtime_error(error.message ? error.message : "HEIF decode failed");
    }
}
static void write_u32(FILE* file, std::uint32_t value) {
    const unsigned char bytes[4] = {static_cast<unsigned char>(value), static_cast<unsigned char>(value >> 8),
                                  static_cast<unsigned char>(value >> 16), static_cast<unsigned char>(value >> 24)};
    if (std::fwrite(bytes, 1, 4, file) != 4) throw std::runtime_error("HEIF output write failed");
}
static bool dimensions(int width, int height) {
    return width > 0 && height > 0 && width <= 32768 && height <= 32768 &&
           std::uint64_t(width) * std::uint64_t(height) <= max_pixels;
}
int wmain(int argc, wchar_t** argv) {
    try {
        if (argc != 3) throw std::runtime_error("Expected input and output paths");
        std::unique_ptr<FILE, decltype(&std::fclose)> input(_wfopen(argv[1], L"rb"), std::fclose);
        if (!input) throw std::runtime_error("Cannot open HEIF snapshot");
        if (_fseeki64(input.get(), 0, SEEK_END)) throw std::runtime_error("Cannot seek HEIF snapshot");
        const auto length = _ftelli64(input.get());
        if (length <= 0 || std::uint64_t(length) > max_input) throw std::runtime_error("HEIF input exceeds limit");
        std::rewind(input.get());
        std::vector<unsigned char> bytes(static_cast<std::size_t>(length));
        if (std::fread(bytes.data(), 1, bytes.size(), input.get()) != bytes.size()) throw std::runtime_error("Truncated HEIF snapshot");

        std::unique_ptr<heif_context, decltype(&heif_context_free)> context(heif_context_alloc(), heif_context_free);
        if (!context) throw std::runtime_error("Cannot allocate HEIF context");
        auto limits = *heif_context_get_security_limits(context.get());
        limits.max_image_size_pixels = max_pixels;
        limits.max_color_profile_size = static_cast<std::uint32_t>(max_icc);
        limits.max_memory_block_size = 128ull * 1024 * 1024;
        limits.max_total_memory = 256ull * 1024 * 1024;
        limits.max_items = 4096;
        limits.max_children_per_box = 4096;
        limits.max_sequence_frames = 1;
        limits.max_number_of_tiles = 4096;
        check(heif_context_set_security_limits(context.get(), &limits));
        heif_context_set_max_decoding_threads(context.get(), 0);
        check(heif_context_read_from_memory_without_copy(context.get(), bytes.data(), bytes.size(), nullptr));
        heif_image_handle* raw_handle = nullptr;
        check(heif_context_get_primary_image_handle(context.get(), &raw_handle));
        std::unique_ptr<heif_image_handle, decltype(&heif_image_handle_release)> handle(raw_handle, heif_image_handle_release);
        if (!dimensions(heif_image_handle_get_width(handle.get()), heif_image_handle_get_height(handle.get()))) {
            throw std::runtime_error("HEIF dimensions exceed limit");
        }
        const int depth = heif_image_handle_get_luma_bits_per_pixel(handle.get());
        if (depth < 1 || depth > 16) throw std::runtime_error("Unsupported HEIF sample depth");
        heif_color_profile_nclx* raw_nclx = nullptr;
        const auto nclx_error = heif_image_handle_get_nclx_color_profile(handle.get(), &raw_nclx);
        std::unique_ptr<heif_color_profile_nclx, decltype(&heif_nclx_color_profile_free)> nclx(raw_nclx, heif_nclx_color_profile_free);
        if (nclx_error.code != heif_error_Color_profile_does_not_exist) check(nclx_error);
        if (nclx && (nclx->transfer_characteristics == 16 || nclx->transfer_characteristics == 18)) {
            throw std::runtime_error("HDR PQ/HLG HEIF requires tone mapping and is not supported");
        }
        const std::size_t icc_size = heif_image_handle_get_raw_color_profile_size(handle.get());
        if (icc_size > max_icc) throw std::runtime_error("HEIF ICC exceeds limit");
        std::vector<unsigned char> icc(icc_size);
        if (!icc.empty()) check(heif_image_handle_get_raw_color_profile(handle.get(), icc.data()));
        std::unique_ptr<heif_decoding_options, decltype(&heif_decoding_options_free)> options(heif_decoding_options_alloc(), heif_decoding_options_free);
        if (!options || options->version < 10) throw std::runtime_error("libheif 1.23.6 or later is required");
        options->strict_decoding = 1;
        options->num_codec_threads = 1;
        // ICC-tagged RGB must retain its source encoding for the shared CMS. With
        // NCLX alone, libheif performs its SDR primaries/transfer conversion to sRGB.
        options->output_image_nclx_profile_passthrough = !icc.empty();
        heif_image* raw_image = nullptr;
        check(heif_decode_image(handle.get(), &raw_image, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, options.get()));
        std::unique_ptr<heif_image, decltype(&heif_image_release)> image(raw_image, heif_image_release);
        const int width = heif_image_get_width(image.get(), heif_channel_interleaved);
        const int height = heif_image_get_height(image.get(), heif_channel_interleaved);
        if (!dimensions(width, height)) throw std::runtime_error("Decoded HEIF dimensions exceed limit");
        int stride = 0;
        const auto* rgba = heif_image_get_plane_readonly(image.get(), heif_channel_interleaved, &stride);
        if (!rgba || stride < width * 4) throw std::runtime_error("Invalid HEIF output plane");
        std::unique_ptr<FILE, decltype(&std::fclose)> output(_wfopen(argv[2], L"wbx"), std::fclose);
        if (!output) throw std::runtime_error("Cannot create HEIF output");
        if (std::fwrite("GLOHEIF1", 1, 8, output.get()) != 8) throw std::runtime_error("HEIF output write failed");
        write_u32(output.get(), width); write_u32(output.get(), height); write_u32(output.get(), depth);
        write_u32(output.get(), static_cast<std::uint32_t>(icc.size()));
        write_u32(output.get(), icc.empty() ? 1 : 0);
        if (!icc.empty() && std::fwrite(icc.data(), 1, icc.size(), output.get()) != icc.size()) throw std::runtime_error("HEIF output write failed");
        const bool associated_alpha = heif_image_is_premultiplied_alpha(image.get()) != 0;
        std::vector<unsigned char> straight(static_cast<std::size_t>(width) * 4);
        for (int row = 0; row < height; ++row) {
            const auto count = static_cast<std::size_t>(width) * 4;
            const auto* source = rgba + static_cast<std::size_t>(row) * stride;
            if (associated_alpha) {
                for (int column = 0; column < width; ++column) {
                    const auto* pixel = source + column * 4;
                    auto* destination = straight.data() + column * 4;
                    const unsigned int alpha = pixel[3];
                    for (int channel = 0; channel < 3; ++channel) {
                        const auto value = alpha ? (unsigned(pixel[channel]) * 255 + alpha / 2) / alpha : 0;
                        destination[channel] = static_cast<unsigned char>(value > 255 ? 255 : value);
                    }
                    destination[3] = pixel[3];
                }
                source = straight.data();
            }
            if (std::fwrite(source, 1, count, output.get()) != count) throw std::runtime_error("HEIF output write failed");
        }
        if (std::fflush(output.get())) throw std::runtime_error("HEIF output flush failed");
        return 0;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "%s\n", error.what());
        return 1;
    }
}
