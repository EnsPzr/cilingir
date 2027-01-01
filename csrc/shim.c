/* libntfs-3g'nin makro/struct alanlarını Rust'a açan ince katman. Mantık içermez. */
#include "config.h"
#include <errno.h>
#include <sys/types.h>
#include <sys/stat.h>
#include "types.h"
#include "attrib.h"
#include "device.h"
#include "dir.h"
#include "inode.h"
#include "layout.h"
#include "logging.h"
#include "ntfstime.h"
#include "reparse.h"
#include "security.h"
#include "unistr.h"
#include "volume.h"

struct ny_time { int64_t sec; int64_t nsec; };
static struct ny_time out(ntfs_time t) { struct timespec s = ntfs2timespec(t); return (struct ny_time){ s.tv_sec, s.tv_nsec }; }
static ntfs_time in(struct ny_time t) { struct timespec s = { t.sec, t.nsec }; return timespec2ntfs(s); }

ntfs_volume *ny_mount(const char *dev, int ro, int recover)
{
	ntfs_log_set_handler(ntfs_log_handler_stderr);
	ntfs_log_clear_levels(NTFS_LOG_LEVEL_INFO | NTFS_LOG_LEVEL_DEBUG | NTFS_LOG_LEVEL_TRACE | NTFS_LOG_LEVEL_ENTER | NTFS_LOG_LEVEL_LEAVE);
	errno = 0;
	return ntfs_mount(dev, ro ? NTFS_MNT_RDONLY : recover ? NTFS_MNT_RECOVER : NTFS_MNT_NONE);
}
int ny_prepare(ntfs_volume *v)
{
	NVolClearCaseSensitive(v);
	NVolClearCompression(v);
	ntfs_set_shown_files(v, FALSE, TRUE, FALSE);
	errno = 0;
	if (ntfs_volume_get_free_space(v)) return -1;
	s64 fm = ntfs_attr_get_free_bits(v->mftbmp_na);
	if (fm >= 0) fm += (v->mftbmp_na->allocated_size - v->mftbmp_na->data_size) << 3;
	v->free_mft_records = fm < 0 ? 0 : fm;
	return 0;
}
void ny_case(ntfs_volume *v, int sensitive) { if (sensitive) NVolSetCaseSensitive(v); else NVolClearCaseSensitive(v); }
int ny_ro(ntfs_volume *v) { return !!NVolReadOnly(v); }
const char *ny_label(ntfs_volume *v) { return v->vol_name; }
struct ntfs_device *ny_dev(ntfs_volume *v) { return v->dev; }
int ny_dirty(ntfs_volume *v) { return !!(v->flags & VOLUME_IS_DIRTY); }
int ny_set_dirty(ntfs_volume *v, int on) { return ntfs_volume_write_flags(v, on ? v->flags | VOLUME_IS_DIRTY : v->flags & ~VOLUME_IS_DIRTY); }
int ny_sync_meta(ntfs_volume *v) { int a = ntfs_inode_sync(v->lcnbmp_ni), b = ntfs_inode_sync(v->mft_ni); return a || b ? -1 : 0; }
struct ny_stat { uint64_t total, free, files, ffree; };
void ny_statfs(ntfs_volume *v, struct ny_stat *s)
{
	u64 f = v->free_clusters < 0 ? 0 : v->free_clusters;
	s->total = (u64)v->nr_clusters << v->cluster_size_bits;
	s->free = f << v->cluster_size_bits;
	u64 mf = s->free >> v->mft_record_size_bits;
	s->files = (v->mftbmp_na->allocated_size << 3) + mf;
	s->ffree = mf + (v->free_mft_records < 0 ? 0 : v->free_mft_records);
}
int ny_same_name(ntfs_volume *v, const ntfschar *a, int al, const ntfschar *b, int bl)
{ return ntfs_names_are_equal(a, al, b, bl, IGNORE_CASE, v->upcase, v->upcase_len); }
int ny_forbidden(ntfs_volume *v, const ntfschar *a, int n) { return ntfs_forbidden_names(v, a, n, TRUE); }

struct ny_ino { uint64_t ino, size, alloc; struct ny_time at, mt, ct; uint32_t seq, links, flags; int dir, extent; };
void ny_istat(ntfs_inode *i, struct ny_ino *o)
{
	o->ino = i->mft_no; o->size = i->data_size; o->alloc = i->allocated_size;
	o->at = out(i->last_access_time); o->mt = out(i->last_data_change_time); o->ct = out(i->last_mft_change_time);
	o->seq = le16_to_cpu(i->mrec->sequence_number); o->links = le16_to_cpu(i->mrec->link_count);
	o->flags = le32_to_cpu(i->flags);
	o->dir = !!(i->mrec->flags & MFT_RECORD_IS_DIRECTORY); o->extent = i->nr_extents == -1;
}
void ny_set_flags(ntfs_inode *i, uint32_t set, uint32_t clear)
{ i->flags = (i->flags | cpu_to_le32(set)) & ~cpu_to_le32(clear); NInoSetDirty(i); NInoFileNameSetDirty(i); }
void ny_set_times(ntfs_inode *i, const struct ny_time *a, const struct ny_time *m)
{ if (a) i->last_access_time = in(*a); if (m) i->last_data_change_time = in(*m); ntfs_inode_update_times(i, NTFS_UPDATE_CTIME); }
void ny_touch(ntfs_inode *i, int data) { ntfs_inode_update_times(i, data ? NTFS_UPDATE_MCTIME : NTFS_UPDATE_CTIME); }
void ny_mark(ntfs_inode *i) { NInoSetDirty(i); }

ntfs_attr *ny_data(ntfs_inode *i, ntfschar *name, uint32_t n) { return ntfs_attr_open(i, AT_DATA, n ? name : AT_UNNAMED, n); }
int ny_data_add(ntfs_inode *i, ntfschar *name, uint8_t n) { return ntfs_attr_add(i, AT_DATA, name, n, NULL, 0); }
int ny_data_del(ntfs_inode *i, ntfschar *name, uint32_t n) { return ntfs_attr_remove(i, AT_DATA, name, n); }
int ny_data_has(ntfs_inode *i, ntfschar *name, uint32_t n) { return ntfs_attr_exist(i, AT_DATA, name, n); }
struct ny_attr { int64_t size, init, alloc; int compressed; };
void ny_astat(ntfs_attr *a, struct ny_attr *o)
{ o->size = a->data_size; o->init = a->initialized_size; o->alloc = a->allocated_size; o->compressed = !!(a->data_flags & ATTR_COMPRESSION_MASK); }
ntfs_inode *ny_create(ntfs_inode *d, const ntfschar *n, uint8_t l, int dir) { return ntfs_create(d, const_cpu_to_le32(0), n, l, dir ? S_IFDIR : S_IFREG); }
ntfs_inode *ny_symlink(ntfs_inode *d, const ntfschar *n, uint8_t l, const ntfschar *t, int tl) { return ntfs_create_symlink(d, const_cpu_to_le32(0), n, l, t, tl); }
