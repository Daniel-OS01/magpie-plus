"""Optional Windows inference subprocess. Only stdin and stdout carry model data."""
import ctypes as c
import json
import os
import struct
import sys
import uuid


def adapters():
    # DirectML device_id uses IDXGIFactory::EnumAdapters order, not WMI order.
    ptr = c.c_void_p

    class Desc(c.Structure):
        _fields_ = [('name', c.c_wchar * 128), ('ids', c.c_uint * 4),
                    ('memory', c.c_size_t * 3), ('luid', c.c_uint * 2)]

    def method(obj, n, *args):
        addr = c.cast(obj, c.POINTER(c.POINTER(ptr)))[0][n]
        return c.WINFUNCTYPE(c.c_long, ptr, *args)(addr)

    factory = ptr()
    iid = uuid.UUID('7b7166ec-21c7-44ae-b21a-c9ae321ae369').bytes_le
    hr = c.WinDLL('dxgi').CreateDXGIFactory(iid, c.byref(factory))
    if hr:
        raise OSError(hr)
    devices = {}
    try:
        for idx in range(32):
            adapter = ptr()
            if method(factory, 7, c.c_uint, c.POINTER(ptr))(factory, idx, c.byref(adapter)):
                break
            try:
                desc = Desc()
                if not method(adapter, 8, c.POINTER(Desc))(adapter, c.byref(desc)):
                    if desc.ids[0] != 0x1414 and desc.memory[0] + desc.memory[2]:
                        devices.setdefault(desc.name, idx)
            finally:
                method(adapter, 2)(adapter)
    finally:
        method(factory, 2)(factory)
    return devices


def serve(kind, device, path, threads):
    import numpy as np
    import onnxruntime as ort

    opts = ort.SessionOptions()
    opts.enable_mem_pattern = False
    opts.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
    opts.intra_op_num_threads = int(threads)
    opts.log_severity_level = 3
    session = ort.InferenceSession(path, opts, providers=[
        ('DmlExecutionProvider', {'device_id': adapters()[device]}), 'CPUExecutionProvider'])
    session.disable_fallback()
    if session.get_providers()[0] != 'DmlExecutionProvider':
        raise RuntimeError("DirectML unavailable")
    if kind == 'text':
        from tokenizers import Tokenizer
        tok = Tokenizer.from_file(os.path.join(os.path.dirname(path), 'tokenizer.json'))
        tok.enable_truncation(max_length=512)
        tok.enable_padding(pad_id=tok.token_to_id('<pad>'), pad_token='<pad>')

    source = sys.stdin.buffer
    while header := source.read(4):
        size, = struct.unpack('<I', header)
        data = source.read(size)
        if kind == 'image':
            pixels = np.frombuffer(data, dtype='<f4').reshape(1, 3, 224, 224)
            vectors, = session.run(['pooler_output'], {'pixel_values': pixels})
        else:
            batch = tok.encode_batch(json.loads(data))
            mask = np.array([x.attention_mask for x in batch], dtype=np.int64)
            hidden, = session.run(['last_hidden_state'], {
                'input_ids': np.array([x.ids for x in batch], dtype=np.int64),
                'attention_mask': mask,
            })
            weights = mask[:, :, None].astype(np.float32)
            vectors = (hidden * weights).sum(1) / weights.sum(1)
        vectors = vectors / np.linalg.norm(vectors, axis=1, keepdims=True)
        sys.stdout.buffer.write(vectors.astype('<f4').tobytes())
        sys.stdout.buffer.flush()


if __name__ == '__main__':
    sys.path.append(sys.argv.pop(1))
    if sys.argv[1] == 'list':
        print(json.dumps(list(adapters())))
    else:
        serve(*sys.argv[1:])
