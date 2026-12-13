// A stand-in for the WinUSBNet assembly of WPinternals, used only by the
// reference harness in this folder.
//
// The original protocol classes (flash app, boot manager, Sahara, Firehose and
// so on) talk to the phone through `MadWizard.WinUSBNet.USBDevice`. This file
// has the same public surface as far as WPinternals.dll uses it, but every
// transfer goes to a scripted phone in memory and is written to a transcript.
// The harness loads this assembly before WPinternals.dll, so the original code
// runs unchanged against a phone that is not there, and the Rust port can be
// asked to produce the same bytes.
//
// Nothing in here touches a real USB device.

using System;
using System.Collections;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Threading;
using System.Threading.Tasks;

[assembly: AssemblyVersion("1.0.0.0")]

namespace MadWizard.WinUSBNet
{
    // ------------------------------------------------------------------
    // The side of the test
    // ------------------------------------------------------------------

    /// <summary>The device end of a fake connection.</summary>
    public interface IFakePhone
    {
        /// <summary>The host wrote <paramref name="data"/> to an OUT pipe.</summary>
        void Write(byte pipe, byte[] data);

        /// <summary>The host reads from an IN pipe. Null means that nothing arrives (a timeout).</summary>
        byte[] Read(byte pipe, int maxLength);

        /// <summary>The host made a control transfer without a data stage towards the host.</summary>
        void Control(byte requestType, byte request, int value, int index, byte[] data);
    }

    /// <summary>One thing that happened on a fake connection.</summary>
    public sealed class FakeEvent
    {
        /// <summary>open, close, write, read, timeout, control, set_timeout, control_timeout, flush, abort, reset.</summary>
        public string Op = "";
        public byte Pipe;
        public byte[] Data = Array.Empty<byte>();
        /// <summary>For a read: the size of the buffer of the host.</summary>
        public int Max;
        /// <summary>For a control transfer: request type, request, value, index. For set_timeout: milliseconds.</summary>
        public int A, B, C, D;
    }

    /// <summary>A phone that answers reads from a fixed queue, whatever is written to it.</summary>
    public sealed class ScriptedPhone : IFakePhone
    {
        private readonly Queue<byte[]> _reads = new Queue<byte[]>();

        public ScriptedPhone() { }

        public ScriptedPhone(IEnumerable<byte[]> reads)
        {
            foreach (byte[] read in reads)
            {
                _reads.Enqueue(read);
            }
        }

        /// <summary>Adds an answer. Null stands for one read that times out.</summary>
        public void Enqueue(byte[] data) { lock (_reads) { _reads.Enqueue(data); } }

        public int Remaining { get { lock (_reads) { return _reads.Count; } } }

        public void Write(byte pipe, byte[] data) { }

        public byte[] Read(byte pipe, int maxLength)
        {
            lock (_reads) { return _reads.Count == 0 ? null : _reads.Dequeue(); }
        }

        public void Control(byte requestType, byte request, int value, int index, byte[] data) { }
    }

    /// <summary>A phone whose answers are computed by delegates.</summary>
    public sealed class CallbackPhone : IFakePhone
    {
        public Action<byte, byte[]> OnWrite;
        public Func<byte, int, byte[]> OnRead;
        public Action<byte, byte, int, int, byte[]> OnControl;

        public void Write(byte pipe, byte[] data) { OnWrite?.Invoke(pipe, data); }
        public byte[] Read(byte pipe, int maxLength) { return OnRead?.Invoke(pipe, maxLength); }
        public void Control(byte requestType, byte request, int value, int index, byte[] data) { OnControl?.Invoke(requestType, request, value, index, data); }
    }

    /// <summary>The registry of fake phones, by device path.</summary>
    public static class FakeUsb
    {
        public sealed class Entry
        {
            public string Path = "";
            public Guid InterfaceGuid;
            public string BusName = "";
            public IFakePhone Phone;
            public byte[] PipeAddresses = new byte[] { 0x81, 0x01 };
            public readonly List<FakeEvent> Transcript = new List<FakeEvent>();
            internal readonly Dictionary<byte, byte[]> Pending = new Dictionary<byte, byte[]>();

            internal void Record(FakeEvent e) { lock (Transcript) { Transcript.Add(e); } }
        }

        private static readonly Dictionary<string, Entry> Entries = new Dictionary<string, Entry>(StringComparer.OrdinalIgnoreCase);
        internal static readonly List<USBNotifier> Notifiers = new List<USBNotifier>();

        /// <summary>Makes a phone appear at a device path. Notifiers are not told; see <see cref="RaiseArrival"/>.</summary>
        public static Entry Register(string path, IFakePhone phone, Guid interfaceGuid, string busName, byte[] pipeAddresses)
        {
            Entry entry = new Entry { Path = path, Phone = phone, InterfaceGuid = interfaceGuid, BusName = busName ?? "" };
            if (pipeAddresses != null && pipeAddresses.Length > 0)
            {
                entry.PipeAddresses = pipeAddresses;
            }
            lock (Entries) { Entries[path] = entry; }
            return entry;
        }

        public static Entry Register(string path, IFakePhone phone)
        {
            return Register(path, phone, Guid.Empty, "", null);
        }

        public static void Unregister(string path) { lock (Entries) { Entries.Remove(path); } }

        public static void Clear()
        {
            lock (Entries) { Entries.Clear(); }
        }

        public static Entry Find(string path)
        {
            lock (Entries) { return Entries.TryGetValue(path, out Entry entry) ? entry : null; }
        }

        public static FakeEvent[] Transcript(string path)
        {
            Entry entry = Find(path) ?? throw new ArgumentException("No fake phone at " + path);
            lock (entry.Transcript) { return entry.Transcript.ToArray(); }
        }

        internal static Entry[] WithGuid(Guid guid)
        {
            lock (Entries) { return Entries.Values.Where(e => e.InterfaceGuid == guid).ToArray(); }
        }

        private static USBNotifier[] NotifiersFor(Guid guid)
        {
            lock (Notifiers) { return Notifiers.Where(n => n.Guid == guid).ToArray(); }
        }

        /// <summary>Tells every notifier of the interface that the device at <paramref name="path"/> arrived.</summary>
        public static void RaiseArrival(Guid guid, string path)
        {
            foreach (USBNotifier notifier in NotifiersFor(guid)) { notifier.OnArrival(path); }
        }

        public static void RaiseRemoval(Guid guid, string path)
        {
            foreach (USBNotifier notifier in NotifiersFor(guid)) { notifier.OnRemoval(path); }
        }

        /// <summary>Releases everything that waits in <see cref="USBNotifier.WaitForNextNodeChange"/>.</summary>
        public static void RaiseNodeChange()
        {
            USBNotifier[] all;
            lock (Notifiers) { all = Notifiers.ToArray(); }
            foreach (USBNotifier notifier in all) { notifier.OnNodeChange(); }
        }
    }

    // ------------------------------------------------------------------
    // The surface that WPinternals.dll is compiled against
    // ------------------------------------------------------------------

    public class USBException : Exception
    {
        public USBException() : base() { }
        public USBException(string message) : base(message) { }
        public USBException(string message, Exception innerException) : base(message, innerException) { }
    }

    public class USBDeviceInfo
    {
        private readonly FakeUsb.Entry _entry;
        internal USBDeviceInfo(FakeUsb.Entry entry) { _entry = entry; }

        public int VID { get { return 0; } }
        public int PID { get { return 0; } }
        public string Manufacturer { get { return ""; } }
        public string DeviceDescription { get { return ""; } }
        public string DevicePath { get { return _entry.Path; } }
        public string BusName { get { return _entry.BusName; } }
    }

    public class USBPipePolicy
    {
        private readonly USBPipe _pipe;
        private int _timeout;
        internal USBPipePolicy(USBPipe pipe) { _pipe = pipe; }

        public bool AllowPartialReads { get; set; } = true;
        public bool AutoClearStall { get; set; }
        public bool AutoFlush { get; set; }
        public bool IgnoreShortPackets { get; set; }
        public bool RawIO { get; set; }
        public bool ShortPacketTerminate { get; set; }

        public int PipeTransferTimeout
        {
            get { return _timeout; }
            set
            {
                _timeout = value;
                _pipe.Entry.Record(new FakeEvent { Op = "set_timeout", Pipe = _pipe.Address, A = value });
            }
        }
    }

    internal sealed class FakeAsyncResult : IAsyncResult
    {
        private readonly ManualResetEvent _done = new ManualResetEvent(true);
        internal int Length;
        internal Exception Error;

        public object AsyncState { get; internal set; }
        public WaitHandle AsyncWaitHandle { get { return _done; } }
        public bool CompletedSynchronously { get { return false; } }
        public bool IsCompleted { get { return true; } }
    }

    public class USBPipe
    {
        internal readonly FakeUsb.Entry Entry;
        private readonly USBPipePolicy _policy;

        internal USBPipe(USBDevice device, FakeUsb.Entry entry, byte address)
        {
            Device = device;
            Entry = entry;
            Address = address;
            _policy = new USBPipePolicy(this);
        }

        public byte Address { get; }
        public USBDevice Device { get; }
        public int MaximumPacketSize { get { return 512; } }
        public USBPipePolicy Policy { get { return _policy; } }
        public bool IsOut { get { return (Address & 0x80) == 0; } }
        public bool IsIn { get { return (Address & 0x80) != 0; } }

        public int Read(byte[] buffer) { return Read(buffer, 0, buffer.Length); }

        public int Read(byte[] buffer, int offset, int length)
        {
            Device.CheckOpen();
            if (!IsIn) { throw new NotSupportedException("Cannot read from a pipe with OUT direction."); }

            byte[] data;
            lock (Entry.Pending)
            {
                if (Entry.Pending.TryGetValue(Address, out data)) { Entry.Pending.Remove(Address); }
                else { data = Entry.Phone.Read(Address, length); }

                if (data != null && data.Length > length)
                {
                    // The rest of the transfer stays for the next read.
                    Entry.Pending[Address] = data.Skip(length).ToArray();
                    data = data.Take(length).ToArray();
                }
            }

            if (data == null)
            {
                Entry.Record(new FakeEvent { Op = "timeout", Pipe = Address, Max = length });
                throw new USBException("Failed to read from pipe.", new TimeoutException("The fake phone has nothing to send."));
            }

            Buffer.BlockCopy(data, 0, buffer, offset, data.Length);
            Entry.Record(new FakeEvent { Op = "read", Pipe = Address, Max = length, Data = data });
            return data.Length;
        }

        public void Write(byte[] buffer) { Write(buffer, 0, buffer.Length); }

        public void Write(byte[] buffer, int offset, int length)
        {
            Device.CheckOpen();
            if (!IsOut) { throw new NotSupportedException("Cannot write to a pipe with IN direction."); }

            byte[] data = new byte[length];
            Buffer.BlockCopy(buffer, offset, data, 0, length);
            Entry.Record(new FakeEvent { Op = "write", Pipe = Address, Data = data });
            Entry.Phone.Write(Address, data);
        }

        public IAsyncResult BeginRead(byte[] buffer, int offset, int length, AsyncCallback userCallback, object stateObject)
        {
            FakeAsyncResult result = new FakeAsyncResult { AsyncState = stateObject };
            try { result.Length = Read(buffer, offset, length); }
            catch (Exception e) { result.Error = e; }
            if (userCallback != null) { ThreadPool.QueueUserWorkItem(_ => userCallback(result)); }
            return result;
        }

        public int EndRead(IAsyncResult asyncResult)
        {
            FakeAsyncResult result = (FakeAsyncResult)asyncResult;
            if (result.Error != null) { throw new USBException("Asynchronous read from pipe has failed.", result.Error); }
            return result.Length;
        }

        public IAsyncResult BeginWrite(byte[] buffer, int offset, int length, AsyncCallback userCallback, object stateObject)
        {
            FakeAsyncResult result = new FakeAsyncResult { AsyncState = stateObject };
            try { Write(buffer, offset, length); }
            catch (Exception e) { result.Error = e; }
            if (userCallback != null) { ThreadPool.QueueUserWorkItem(_ => userCallback(result)); }
            return result;
        }

        public void EndWrite(IAsyncResult asyncResult)
        {
            FakeAsyncResult result = (FakeAsyncResult)asyncResult;
            if (result.Error != null) { throw new USBException("Asynchronous write to pipe has failed.", result.Error); }
        }

        public void Abort() { Entry.Record(new FakeEvent { Op = "abort", Pipe = Address }); }
        public void Reset() { Entry.Record(new FakeEvent { Op = "reset", Pipe = Address }); }

        public void Flush()
        {
            lock (Entry.Pending) { Entry.Pending.Remove(Address); }
            Entry.Record(new FakeEvent { Op = "flush", Pipe = Address });
        }
    }

    public class USBPipeCollection : IEnumerable<USBPipe>
    {
        private readonly USBPipe[] _pipes;
        internal USBPipeCollection(USBPipe[] pipes) { _pipes = pipes; }

        public USBPipe this[byte pipeAddress]
        {
            get
            {
                foreach (USBPipe pipe in _pipes) { if (pipe.Address == pipeAddress) { return pipe; } }
                throw new IndexOutOfRangeException();
            }
        }

        public IEnumerator<USBPipe> GetEnumerator() { return ((IEnumerable<USBPipe>)_pipes).GetEnumerator(); }
        IEnumerator IEnumerable.GetEnumerator() { return _pipes.GetEnumerator(); }
    }

    public class USBDevice : IDisposable
    {
        private readonly FakeUsb.Entry _entry;
        private bool _disposed;

        public USBDevice(string devicePathName)
        {
            _entry = FakeUsb.Find(devicePathName) ?? throw new USBException("Failed to open device.");
            USBPipe[] pipes = _entry.PipeAddresses.Select(address => new USBPipe(this, _entry, address)).ToArray();
            Pipes = new USBPipeCollection(pipes);
            // Like the original: the first pipe of each direction.
            InputPipe = pipes.FirstOrDefault(p => p.IsIn);
            OutputPipe = pipes.FirstOrDefault(p => p.IsOut);
            _entry.Record(new FakeEvent { Op = "open" });
        }

        public USBPipe InputPipe { get; }
        public USBPipe OutputPipe { get; }
        public USBPipeCollection Pipes { get; }

        private int _controlTimeout;
        public int ControlPipeTimeout
        {
            get { return _controlTimeout; }
            set
            {
                _controlTimeout = value;
                _entry.Record(new FakeEvent { Op = "control_timeout", A = value });
            }
        }

        internal void CheckOpen()
        {
            if (_disposed) { throw new ObjectDisposedException("USB device object has been disposed."); }
        }

        public void ControlOut(byte requestType, byte request, int value, int index)
        {
            ControlOut(requestType, request, value, index, Array.Empty<byte>());
        }

        public void ControlOut(byte requestType, byte request, int value, int index, byte[] buffer)
        {
            CheckOpen();
            _entry.Record(new FakeEvent { Op = "control", A = requestType, B = request, C = value, D = index, Data = (byte[])buffer.Clone() });
            _entry.Phone.Control(requestType, request, value, index, buffer);
        }

        public static USBDeviceInfo[] GetDevices(Guid guid)
        {
            return FakeUsb.WithGuid(guid).Select(entry => new USBDeviceInfo(entry)).ToArray();
        }

        public static USBDeviceInfo[] GetDevices(string guidString) { return GetDevices(new Guid(guidString)); }

        public void Dispose()
        {
            if (!_disposed)
            {
                _disposed = true;
                _entry.Record(new FakeEvent { Op = "close" });
            }
            GC.SuppressFinalize(this);
        }
    }

    public delegate void USBEventHandler(object sender, USBEvent e);

    public enum USBEventType
    {
        DeviceArrival,
        DeviceRemoval,
    }

    public class USBEvent : EventArgs
    {
        public Guid Guid;
        public string DevicePath;
        public USBEventType Type;

        internal USBEvent(USBEventType type, Guid guid, string devicePath)
        {
            Guid = guid;
            DevicePath = devicePath;
            Type = type;
        }
    }

    public class USBNotifier : IDisposable
    {
        private readonly Guid _guid;
        private EventHandler<USBEvent> _arrival;
        private TaskCompletionSource<bool> _nodeChange = NewSource();

        private static TaskCompletionSource<bool> NewSource()
        {
            return new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        }

        public USBNotifier(string guidString) : this(new Guid(guidString)) { }

        public USBNotifier(Guid guid)
        {
            _guid = guid;
            lock (FakeUsb.Notifiers) { FakeUsb.Notifiers.Add(this); }
        }

        // Like the original, a new subscriber is told about the devices that are already there.
        public event EventHandler<USBEvent> Arrival
        {
            add
            {
                _arrival -= value;
                _arrival += value;
                foreach (USBDeviceInfo device in USBDevice.GetDevices(Guid))
                {
                    _arrival(this, new USBEvent(USBEventType.DeviceArrival, Guid, device.DevicePath));
                }
            }
            remove { _arrival -= value; }
        }

        public event EventHandler<USBEvent> Removal;

        public Guid Guid { get { return _guid; } }

        internal void OnArrival(string devicePath)
        {
            _arrival?.Invoke(this, new USBEvent(USBEventType.DeviceArrival, _guid, devicePath));
        }

        internal void OnRemoval(string devicePath)
        {
            Removal?.Invoke(this, new USBEvent(USBEventType.DeviceRemoval, _guid, devicePath));
        }

        internal void OnNodeChange()
        {
            TaskCompletionSource<bool> previous = Interlocked.Exchange(ref _nodeChange, NewSource());
            previous.TrySetResult(true);
        }

        public async Task WaitForNextNodeChange()
        {
            await Volatile.Read(ref _nodeChange).Task.ConfigureAwait(false);
        }

        public void Dispose()
        {
            lock (FakeUsb.Notifiers) { FakeUsb.Notifiers.Remove(this); }
            GC.SuppressFinalize(this);
        }
    }
}
