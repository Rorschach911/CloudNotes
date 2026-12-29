/** A single-store database. Resolve writes only after the transaction commits. */
export function indexedStore(database: string, storeName: string) {
  return async function withStore<T>(
    mode: IDBTransactionMode, run: (store: IDBObjectStore, set: (result: T) => void) => void,
  ) {
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
      const request = indexedDB.open(database, 1);
      request.onupgradeneeded = () => request.result.createObjectStore(storeName);
      request.onblocked = () => reject(new Error("无法打开本机存储。"));
      request.onerror = () => reject(request.error);
      request.onsuccess = () => resolve(request.result);
    });
    try {
      return await new Promise<T>((resolve, reject) => {
        let value: T;
        const tx = db.transaction(storeName, mode);
        tx.oncomplete = () => resolve(value);
        tx.onabort = () => reject(tx.error ?? new Error("本机存储事务失败。"));
        run(tx.objectStore(storeName), result => { value = result; });
      });
    } finally {
      db.close();
    }
  };
}
