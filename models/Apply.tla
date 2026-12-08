------------------------------- MODULE Apply -------------------------------
(* Two runs of `hoist apply` on one region (ADR 0002), each stopped between *)
(* any two calls and run again, and a cloud that shows a create late. The   *)
(* region lacks two things that need nothing of each other: a rule of its   *)
(* security group and its Postgres, whose password is kept with optokens.   *)
(*                                                                          *)
(* One action for each call that reads or makes one of them, as the        *)
(* simulation lets them through (crates/hoist/examples/sim.rs): each line   *)
(* it prints is one step of this model.                                     *)
EXTENDS Naturals, Sequences

CONSTANTS
    Begins,   \* the applies begun, at most
    AtOnce    \* TRUE: one may begin beside another while no password is kept

VARIABLES
    pc,       \* each run's next call, "" when none is under way
    saw,      \* what each run's last read showed it
    calls,    \* the creates each run made
    pw,       \* the password each run holds, 0 for none
    kept,     \* the password optokens holds, 0 for none
    puts,     \* the passwords made: each is new
    made,     \* the password of each Postgres made
    late,     \* what the cloud made and does not show yet
    shown,    \* what the cloud shows
    begun

vars == <<pc, saw, calls, pw, kept, puts, made, late, shown, begun>>

Runs == 1..2
None == [rule |-> FALSE, postgres |-> FALSE]
NoCalls == [rule |-> 0, postgres |-> 0]

Init ==
    /\ pc = [r \in Runs |-> ""]
    /\ saw = [r \in Runs |-> None]
    /\ calls = [r \in Runs |-> NoCalls]
    /\ pw = [r \in Runs |-> 0]
    /\ kept = 0
    /\ puts = 0
    /\ made = <<>>
    /\ late = None
    /\ shown = None
    /\ begun = 0

Begin(r) ==
    /\ pc[r] = ""
    /\ begun < Begins
    /\ AtOnce \/ kept # 0 \/ \A o \in Runs : pc[o] = ""
    /\ begun' = begun + 1
    /\ pc' = [pc EXCEPT ![r] = "read_rule"]
    /\ saw' = [saw EXCEPT ![r] = None]
    /\ calls' = [calls EXCEPT ![r] = NoCalls]
    /\ pw' = [pw EXCEPT ![r] = 0]
    /\ UNCHANGED <<kept, puts, made, late, shown>>

ReadRule(r) ==
    /\ pc[r] = "read_rule"
    /\ saw' = [saw EXCEPT ![r].rule = shown.rule]
    /\ pc' = [pc EXCEPT ![r] = "read_postgres"]
    /\ UNCHANGED <<calls, pw, kept, puts, made, late, shown, begun>>

(* `cloud::next`: the first step neither shown nor taken by this run; with *)
(* one taken and not shown, the region is read again; else the run ends.   *)
NextCall(s, c) ==
    CASE ~s.rule /\ c.rule = 0 -> "create_rule"
      [] ~s.postgres /\ c.postgres = 0 -> "get"
      [] s.rule /\ s.postgres -> ""
      [] OTHER -> "read_rule"

ReadPostgres(r) ==
    /\ pc[r] = "read_postgres"
    /\ saw' = [saw EXCEPT ![r].postgres = shown.postgres]
    /\ pc' = [pc EXCEPT ![r] = NextCall(saw'[r], calls[r])]
    /\ UNCHANGED <<calls, pw, kept, puts, made, late, shown, begun>>

(* A create the cloud made: its answer comes, or is lost and ends the run. *)
Answered(r) == \E next \in {"read_rule", ""} : pc' = [pc EXCEPT ![r] = next]
Late(x) == late' = [late EXCEPT ![x] = ~shown[x]]

CreateRule(r) ==
    /\ pc[r] = "create_rule"
    /\ calls' = [calls EXCEPT ![r].rule = @ + 1]
    /\ Late("rule")
    /\ Answered(r)
    /\ UNCHANGED <<saw, pw, kept, puts, made, shown, begun>>

(* `optokens get --fresh`: a password kept is used, never written over.    *)
Get(r) ==
    /\ pc[r] = "get"
    /\ pw' = [pw EXCEPT ![r] = kept]
    /\ pc' = [pc EXCEPT ![r] = IF kept = 0 THEN "put" ELSE "create_postgres"]
    /\ UNCHANGED <<saw, calls, kept, puts, made, late, shown, begun>>

(* `optokens put --now`: the last one written is the one kept.             *)
Put(r) ==
    /\ pc[r] = "put"
    /\ puts' = puts + 1
    /\ kept' = puts'
    /\ pw' = [pw EXCEPT ![r] = puts']
    /\ pc' = [pc EXCEPT ![r] = "create_postgres"]
    /\ UNCHANGED <<saw, calls, made, late, shown, begun>>

CreatePostgres(r) ==
    /\ pc[r] = "create_postgres"
    /\ calls' = [calls EXCEPT ![r].postgres = @ + 1]
    /\ made' = Append(made, pw[r])
    /\ Late("postgres")
    /\ Answered(r)
    /\ UNCHANGED <<saw, pw, kept, puts, shown, begun>>

Show(x) ==
    /\ late[x]
    /\ late' = [late EXCEPT ![x] = FALSE]
    /\ shown' = [shown EXCEPT ![x] = TRUE]
    /\ UNCHANGED <<pc, saw, calls, pw, kept, puts, made, begun>>

Stop(r) ==
    /\ pc[r] # ""
    /\ pc' = [pc EXCEPT ![r] = ""]
    /\ UNCHANGED <<saw, calls, pw, kept, puts, made, late, shown, begun>>

Next ==
    \/ \E r \in Runs :
        \/ Begin(r) \/ ReadRule(r) \/ ReadPostgres(r) \/ CreateRule(r)
        \/ Get(r) \/ Put(r) \/ CreatePostgres(r) \/ Stop(r)
    \/ \E x \in {"rule", "postgres"} : Show(x)

Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ pc \in [Runs -> {"", "read_rule", "read_postgres", "create_rule",
                        "get", "put", "create_postgres"}]
    /\ saw \in [Runs -> [rule : BOOLEAN, postgres : BOOLEAN]]
    /\ pw \in [Runs -> 0..Begins]
    /\ kept \in 0..Begins
    /\ late \in [rule : BOOLEAN, postgres : BOOLEAN]
    /\ shown \in [rule : BOOLEAN, postgres : BOOLEAN]
    /\ begun \in 0..Begins

(* Within one apply, a step the cloud does not show yet is waited for,     *)
(* never taken twice.                                                      *)
StepNeverTakenTwice ==
    \A r \in Runs : calls[r].rule <= 1 /\ calls[r].postgres <= 1

(* The password kept is the one every Postgres was made with.              *)
PostgresPasswordNeverLost == \A i \in DOMAIN made : made[i] = kept

(* Not promised (ADR 0002), and broken: however many applies, one Postgres. *)
PostgresMadeOnce == Len(made) <= 1
=============================================================================
