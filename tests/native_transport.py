"""Synthetic transport faults; not evidence of registration on a real ledger.
Run with PV_NATIVE_EXE pointing at the built companion. Standard library only.
"""
import copy, http.server, json, os, socket, subprocess, tempfile, threading, time, unittest
from pathlib import Path
EXE=os.environ.get('PV_NATIVE_EXE',str(Path(__file__).parents[1]/'.runtime/target/release/pv-anchor-native.exe'))
NODE='ab'*32
def request():
 c={k:format(i,'064x') for i,k in enumerate(['evidence_bundle_id','input_hash','canonical_report_hash','manifest_hash','replay_checks_hash','evidence_md_hash'],1)}
 c.update(schema_version='ippan.evidence-l1-anchor-record/1',workflow_type='synthetic-transport-fixture',workflow_version='1',verifier_version='test',produced_at_logical=1)
 return dict(schema_version='ippan.evidence-l1-anchor-submit-request/2',anchor_hash='cd'*32,operator_key_ref='key:'+'12'*8,operator_public_key='12'*32,signature='34'*64,commitment=c)
class Handler(http.server.BaseHTTPRequestHandler):
 def log_message(self,*a):pass
 def reply(self,status,value):
  raw=json.dumps(value).encode();self.send_response(status);self.send_header('Content-Length',str(len(raw)));self.end_headers();self.wfile.write(raw)
 def do_GET(self):
  s=self.server
  if self.path=='/v1/network/nodes':return self.reply(200,{'nodes':[{'node_id':s.node}]})
  if self.path.startswith('/v1/rounds/'):return self.reply(200,{'round_id':1,'status':'finalized','first_block_number':1,'last_block_number':16,'finalized_at_unix_secs':123})
  if not s.present:return self.reply(404,{})
  view=copy.deepcopy(s.req);view.update(evidence_bundle_id=s.req['commitment']['evidence_bundle_id'],status='confirmed' if s.confirmed else 'pending',round_id=1 if s.confirmed else None,confirmed_at_logical=123 if s.confirmed else None,submitted_at_logical=1)
  view['anchor_hash']=s.hash
  return self.reply(200,view)
 def do_POST(self):
  s=self.server;body=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
  if self.path=='/v1/anchors/verify':
   assert body['commitment']==s.req['commitment']
   return self.reply(200,dict(verified=True,anchor_hash_match=True,commitment_match=True,anchor_hash=s.req['anchor_hash']))
  s.posts+=1
  if s.reject:return self.reply(422,{})
  s.present=True
  if getattr(s,'delay',False):time.sleep(0.8)
  if s.lose:
   self.connection.shutdown(socket.SHUT_RDWR);self.connection.close();return
  return self.reply(200,{'schema_version':'test-response','status':'pending','reference':'test-only'})
class Transport(unittest.TestCase):
 def setUp(self):
  self.tmp=tempfile.TemporaryDirectory();self.root=Path(self.tmp.name)
  self.s=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler)
  for k,v in dict(req=request(),node=NODE,hash='cd'*32,present=False,confirmed=False,posts=0,reject=False,lose=False).items():setattr(self.s,k,v)
  self.thread=threading.Thread(target=self.s.serve_forever,daemon=True);self.thread.start()
  self.endpoint=f'http://127.0.0.1:{self.s.server_port}'
  (self.root/'request.json').write_text(json.dumps(self.s.req))
  self.runcli('prepare','--request',str(self.root/'request.json'),'--endpoint',self.endpoint,'--node-id',NODE)
 def tearDown(self):self.s.shutdown();self.s.server_close();self.tmp.cleanup()
 def runcli(self,command,*args,ok=True):
  r=subprocess.run([EXE,command,'--directory',str(self.root/'job'),*args],capture_output=True,env=dict(os.environ,SYNTHETIC_API_TOKEN='disposable-unit-test-only'))
  self.assertNotIn(b'disposable-unit-test-only',r.stdout+r.stderr)
  if ok:self.assertEqual(r.returncode,0,r.stderr.decode());return json.loads(r.stdout)
  self.assertNotEqual(r.returncode,0);return r
 def send(self):return self.runcli('submit','--token-env','SYNTHETIC_API_TOKEN','--timeout-seconds','1')
 def test_pending_then_restart_confirmed_no_second_post(self):
  j=self.send();self.assertEqual(j['state'],'registered');self.assertFalse(j['recovered_after_uncertain'])
  self.s.confirmed=True;j=self.send();self.assertEqual(j['state'],'confirmed');self.assertEqual(self.s.posts,1)
 def test_lost_response_recovers_by_hash(self):
  self.s.lose=True;j=self.send();self.assertEqual(j['state'],'registered');self.assertTrue(j['recovered_after_uncertain']);self.send();self.assertEqual(self.s.posts,1)
 def test_wrong_instance_prevents_send(self):
  self.s.node='ef'*32;self.runcli('submit','--token-env','SYNTHETIC_API_TOKEN',ok=False);self.assertEqual(self.s.posts,0)
 def test_wrong_hash_rejected(self):
  self.s.present=True;self.s.hash='ef'*32;self.runcli('reconcile',ok=False);self.assertEqual(self.s.posts,0)
 def test_native_rejection_persisted(self):
  self.s.reject=True;j=self.send();self.assertEqual(j['state'],'rejected');self.assertEqual(j['attempts'],1)
 def test_uncertain_not_found_never_automatically_reposts(self):
  p=self.root/'job/job.json';j=json.loads(p.read_text());j['state']='uncertain';j['attempts']=1;p.write_text(json.dumps(j))
  j=self.send();self.assertEqual(j['state'],'uncertain');self.assertEqual(self.s.posts,0)
 def test_immutable_request_and_checksum(self):
  p=self.root/'job/job.json';j=json.loads(p.read_text());j['request']['commitment']['produced_at_logical']=2;p.write_text(json.dumps(j));self.runcli('status',ok=False)
 def test_concurrent_submit_has_one_owner(self):
  self.s.delay=True
  child=subprocess.Popen([EXE,'submit','--directory',str(self.root/'job'),'--token-env','SYNTHETIC_API_TOKEN'],stdout=subprocess.PIPE,stderr=subprocess.PIPE,env=dict(os.environ,SYNTHETIC_API_TOKEN='disposable-unit-test-only'))
  until=time.monotonic()+3
  while self.s.posts==0 and time.monotonic()<until:time.sleep(0.01)
  self.runcli('submit','--token-env','SYNTHETIC_API_TOKEN',ok=False)
  out,err=child.communicate(timeout=5);self.assertEqual(child.returncode,0,err);self.assertEqual(json.loads(out)['state'],'registered');self.assertEqual(self.s.posts,1)
 def test_node_unavailable_preserves_prepared_job(self):
  self.s.shutdown();self.s.server_close()
  self.runcli('reconcile','--timeout-seconds','1',ok=False)
  j=self.runcli('status');self.assertEqual(j['state'],'not_sent');self.assertEqual(j['attempts'],0)
if __name__=='__main__':unittest.main()
